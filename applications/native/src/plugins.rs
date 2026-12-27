#[cfg_attr(
    not(test),
    expect(dead_code, reason = "the plugin screens of section 10 use the rest")
)]
pub(crate) mod words;
use crate::design::controls::{accent, button, input};
use crate::{
    State,
    app::Session,
    local::json,
    navigation::{self, Destination, Pending, Request},
    reader::{object, post, string},
};
use rune::{Color, El, Key, Mods, ScrollSpec, TextEdit, TextStyle, Tx, col, row, text};
use rune_http::{Client, Request as HttpRequest};
use rune_json::Value;
use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};

const INK: u32 = 0x282622;
const MUTED: u32 = 0x655e53;
const UNAVAILABLE: &str = "Plugins unavailable. Try again.";
const WORKSPACE_CHANGED: &str = "Workspace changed. Try again.";
const WORKSPACE_UNAVAILABLE: &str = "Workspace unavailable. Try again.";
const INSTALL_UNKNOWN: &str =
    "Install outcome unknown. Refresh to check status before installing again.";
const EDIT_UNKNOWN: &str = "Change outcome unknown. Refresh before trying again.";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Team {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PluginState {
    Available,
    Enabled,
    Disabled,
}

impl PluginState {
    fn label(self) -> &'static str {
        match self {
            Self::Available => "available",
            Self::Enabled => "enabled",
            Self::Disabled => "disabled",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Contribution {
    kind: String,
    label: String,
    slot: Option<String>,
    agent: Option<String>,
    what: Option<String>,
    edited: bool,
    entity: Option<String>,
}

impl Contribution {
    fn line(&self) -> String {
        let mut line = match (self.kind.as_str(), self.slot.as_deref()) {
            ("document", Some(slot)) => format!("document ({slot}) · {}", self.label),
            _ => format!("{} · {}", self.kind, self.label),
        };
        if let Some(agent) = &self.agent {
            line.push_str(&format!(" · {agent}"));
        }
        if let Some(what) = &self.what {
            line.push_str(&format!(" · {what}"));
        }
        if self.edited {
            line.push_str(" · edited");
        }
        line
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plugin {
    id: String,
    name: String,
    version: String,
    description: Option<String>,
    state: PluginState,
    team_id: Option<String>,
    source: Option<String>,
    contributions: Vec<Contribution>,
}

impl Plugin {
    fn display(&self, teams: &[Team]) -> String {
        let mut meta = Vec::new();
        if !self.version.is_empty() {
            meta.push(self.version.as_str());
        }
        meta.push(self.state.label());
        let team_label = self.team_id.as_deref().map(|id| {
            teams
                .iter()
                .find(|team| team.id == id)
                .map(|team| team.name.as_str())
                .unwrap_or(id)
        });
        if let Some(team) = team_label {
            meta.push(team);
        }
        if let Some(source) = self.source.as_deref() {
            meta.push(source);
        }
        let mut out = format!("{}\n{}", words::plugin_name(&self.name), meta.join(" · "));
        if let Some(description) = &self.description {
            out.push('\n');
            out.push_str(description);
        }
        for contribution in &self.contributions {
            out.push('\n');
            out.push_str(&contribution.line());
        }
        out
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Catalog {
    query: String,
    teams: Vec<Team>,
    plugins: Vec<Plugin>,
}

fn non_empty<'a>(value: &'a Value, field: &str) -> Option<&'a str> {
    string(value, field)
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn parse_teams(data: &Value, expected_user: &str) -> navigation::Result<Vec<Team>> {
    let user = data.get("user").ok_or("Unexpected plugins response.")?;
    if string(user, "id") != Some(expected_user) {
        return Err(WORKSPACE_CHANGED);
    }
    let rows = user
        .get("teams")
        .and_then(Value::as_array)
        .ok_or("Unexpected plugins response.")?;
    let mut seen = HashSet::new();
    let mut teams = Vec::new();
    for row in rows {
        let Some(id) = string(row, "id").filter(|id| !id.trim().is_empty()) else {
            continue;
        };
        let Some(name) = non_empty(row, "name") else {
            continue;
        };
        if seen.insert(id) {
            teams.push(Team {
                id: id.to_owned(),
                name: name.to_owned(),
            });
        }
    }
    Ok(teams)
}

fn parse_source(value: &Value) -> Option<String> {
    let source = value.get("source")?;
    let kind = non_empty(source, "kind")?;
    if kind == "bundled" {
        return Some("bundled".into());
    }
    let address = non_empty(source, "address")?;
    let missing = matches!(kind, "folder" | "zip")
        && source.get("found").and_then(Value::as_bool) == Some(false);
    Some(if missing {
        format!("{kind}: {address} (missing)")
    } else {
        format!("{kind}: {address}")
    })
}

fn parse_plugins(data: &Value) -> navigation::Result<Vec<Plugin>> {
    let rows = data.as_array().ok_or("Unexpected plugins response.")?;
    let mut seen = HashSet::new();
    let mut plugins = Vec::new();
    for row in rows {
        let Some(id) = string(row, "id").filter(|id| !id.trim().is_empty()) else {
            continue;
        };
        let Some(name) = non_empty(row, "name") else {
            continue;
        };
        let state = match string(row, "state") {
            Some("available") => PluginState::Available,
            Some("enabled") => PluginState::Enabled,
            Some("disabled") => PluginState::Disabled,
            _ => continue,
        };
        if !seen.insert(id) {
            continue;
        }
        let version = non_empty(row, "version").unwrap_or("").to_owned();
        let description = non_empty(row, "description").map(str::to_owned);
        let (team_id, source, contributions) = if state == PluginState::Available {
            let Some(adds) = row.get("adds").and_then(Value::as_array) else {
                continue;
            };
            let contributions = adds
                .iter()
                .filter_map(|item| {
                    Some(Contribution {
                        kind: non_empty(item, "kind")?.to_owned(),
                        label: non_empty(item, "label")?.to_owned(),
                        slot: non_empty(item, "slot").map(str::to_owned),
                        agent: non_empty(item, "agent").map(str::to_owned),
                        what: non_empty(item, "what").map(str::to_owned),
                        edited: false,
                        entity: None,
                    })
                })
                .collect();
            (None, None, contributions)
        } else {
            let Some(scope) = row.get("scope") else {
                continue;
            };
            if string(scope, "kind") != Some("team") {
                continue;
            }
            let Some(team_id) = string(scope, "teamId").filter(|id| !id.trim().is_empty()) else {
                continue;
            };
            let Some(items) = row.get("contributions").and_then(Value::as_array) else {
                continue;
            };
            let agent_names: HashMap<&str, &str> = items
                .iter()
                .filter(|item| string(item, "kind") == Some("agent"))
                .filter_map(|item| Some((non_empty(item, "entityId")?, non_empty(item, "label")?)))
                .collect();
            let contributions = items
                .iter()
                .filter_map(|item| {
                    let kind = non_empty(item, "kind")?.to_owned();
                    let agent = string(item, "agentId")
                        .and_then(|agent_id| agent_names.get(agent_id).copied())
                        .map(str::to_owned);
                    let restorable = kind != "mcp_server";
                    let entity = restorable
                        .then(|| {
                            string(item, "key")
                                .filter(|value| !value.trim().is_empty())
                                .or_else(|| {
                                    string(item, "entityId")
                                        .filter(|value| !value.trim().is_empty())
                                })
                                .map(str::to_owned)
                        })
                        .flatten();
                    Some(Contribution {
                        kind,
                        label: non_empty(item, "label")?.to_owned(),
                        slot: non_empty(item, "slot").map(str::to_owned),
                        agent,
                        what: None,
                        edited: restorable && non_empty(item, "detachedAt").is_some(),
                        entity,
                    })
                })
                .collect();
            (Some(team_id.to_owned()), parse_source(row), contributions)
        };
        plugins.push(Plugin {
            id: id.to_owned(),
            name: name.to_owned(),
            version,
            description,
            state,
            team_id,
            source,
            contributions,
        });
    }
    Ok(plugins)
}

pub struct Search(pub String);

impl Request for Search {
    type Output = Catalog;

    fn run(self, client: &Client, session: &Session) -> navigation::Result<Self::Output> {
        let user_data = post(client, &session.link, "/api/actions/open_user", object([]))
            .map_err(|_| UNAVAILABLE)?;
        let teams = parse_teams(&user_data, &session.user)?;
        let query = self.0.trim();
        let body = if query.is_empty() {
            object([])
        } else {
            object([("text", query.into())])
        };
        let plugin_data = post(client, &session.link, "/api/actions/search_plugins", body)
            .map_err(|_| UNAVAILABLE)?;
        let plugins = parse_plugins(&plugin_data)?;
        Ok(Catalog {
            query: query.to_owned(),
            teams,
            plugins,
        })
    }
}

#[derive(Debug, PartialEq, Eq)]
enum InstallOutcome {
    Installed { id: String },
    Refused(&'static str),
    Unknown(&'static str),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
enum SourceKind {
    #[default]
    Git,
    Folder,
    Zip,
}

impl SourceKind {
    const ALL: [Self; 3] = [Self::Git, Self::Folder, Self::Zip];

    fn meta(self) -> [&'static str; 5] {
        match self {
            Self::Git => [
                "git",
                "url",
                "A git address",
                "https://github.com/owner/repository",
                "The address of the repository the plugin is in.",
            ],
            Self::Folder => [
                "folder",
                "path",
                "A folder",
                "/path/to/the/plugin",
                "A folder on the computer HyperIdle runs on.",
            ],
            Self::Zip => [
                "zip",
                "path",
                "A zip file",
                "/path/to/the/plugin.zip",
                "A zip file on the computer HyperIdle runs on.",
            ],
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum InstallSource {
    Bundled(String),
    External(SourceKind, String),
}

fn install_body(kind: &str, key: &str, value: &str, team: &str) -> Value {
    let scope = object([("kind", "team".into()), ("teamId", team.into())]);
    object([(
        "source",
        object([("kind", kind.into()), (key, value.into()), ("scope", scope)]),
    )])
}

fn source_body(kind: SourceKind, address: &str, team: &str) -> Value {
    let [api_kind, key, ..] = kind.meta();
    install_body(api_kind, key, address, team)
}

struct Install {
    source: InstallSource,
    team: String,
}

impl Request for Install {
    type Output = InstallOutcome;
    fn writes(&self) -> bool {
        true
    }

    fn run(self, client: &Client, session: &Session) -> navigation::Result<Self::Output> {
        let team = self.team.trim();
        let (is_external, expected_kind, expected_address, body) = match &self.source {
            InstallSource::Bundled(name) => {
                let name = name.trim();
                if name.is_empty() || team.is_empty() {
                    return Ok(InstallOutcome::Refused(
                        "Choose a plugin and team before installing.",
                    ));
                }
                (
                    false,
                    "bundled",
                    name,
                    install_body("bundled", "name", name, team),
                )
            }
            InstallSource::External(kind, address) => {
                let address = address.trim();
                if address.is_empty() {
                    return Ok(InstallOutcome::Refused("Say where the plugin is."));
                }
                if team.is_empty() {
                    return Ok(InstallOutcome::Refused(
                        "Pick a team to install the plugin for.",
                    ));
                }
                (
                    true,
                    kind.meta()[0],
                    address,
                    source_body(*kind, address, team),
                )
            }
        };
        let request =
            HttpRequest::post(format!("{}/api/actions/edit_plugin", session.link.endpoint))
                .header("X-API-Key", &session.link.key)
                .header("Content-Type", "application/json")
                .timeout(Duration::from_secs(15))
                .body(body.to_string().into_bytes());
        let Ok(response) = crate::transport::send(client, &request) else {
            return Ok(InstallOutcome::Unknown(INSTALL_UNKNOWN));
        };
        let status = response.status();
        match status {
            401 | 403 => return Ok(InstallOutcome::Refused(UNAVAILABLE)),
            400 => {
                return Ok(InstallOutcome::Refused(if is_external {
                    "Install rejected. Check the source and team, then try again."
                } else {
                    "Install rejected. Check the plugin and team, then try again."
                }));
            }
            200 | 422 => {}
            _ => return Ok(InstallOutcome::Unknown(INSTALL_UNKNOWN)),
        }
        let Ok(bytes) = response.read_to_end_limited(8 * 1024 * 1024) else {
            return Ok(InstallOutcome::Unknown(INSTALL_UNKNOWN));
        };
        let Some(root) = std::str::from_utf8(&bytes).ok().and_then(json) else {
            return Ok(InstallOutcome::Unknown(INSTALL_UNKNOWN));
        };
        match (status, root.get("ok").and_then(Value::as_bool)) {
            (200, Some(true)) => {
                let valid = root.get("data").and_then(|data| {
                    let id = string(data, "id").filter(|id| !id.trim().is_empty())?;
                    let installed_name = non_empty(data, "name")?;
                    let state = string(data, "state")?;
                    let scope = data.get("scope")?;
                    let source = data.get("source")?;
                    let found_ok = source.get("found").and_then(Value::as_bool).is_some();
                    if (!is_external && installed_name != expected_address)
                        || !matches!(state, "enabled" | "disabled")
                        || string(scope, "kind") != Some("team")
                        || string(scope, "teamId") != Some(team)
                        || string(source, "kind") != Some(expected_kind)
                        || string(source, "address") != Some(expected_address)
                        || !found_ok
                    {
                        return None;
                    }
                    Some(id.to_owned())
                });
                Ok(match valid {
                    Some(id) => InstallOutcome::Installed { id },
                    None => InstallOutcome::Unknown(INSTALL_UNKNOWN),
                })
            }
            (422, Some(false)) => {
                let Some(problems) = root.get("problems").and_then(Value::as_array) else {
                    return Ok(InstallOutcome::Unknown(INSTALL_UNKNOWN));
                };
                if problems.is_empty() || !problems.iter().all(|p| string(p, "code").is_some()) {
                    return Ok(InstallOutcome::Unknown(INSTALL_UNKNOWN));
                }
                let message = if problems
                    .iter()
                    .any(|p| string(p, "code") == Some("no_person"))
                {
                    UNAVAILABLE
                } else if problems
                    .iter()
                    .any(|p| string(p, "code") == Some("unknown_team"))
                {
                    "Selected team was not found. Refresh and try again."
                } else if problems
                    .iter()
                    .any(|p| string(p, "code") == Some("install_failed"))
                {
                    if is_external {
                        "Could not install plugin. Check the source and try again."
                    } else {
                        "Could not install bundled plugin. Refresh and try again."
                    }
                } else {
                    "Install rejected. Refresh and try again."
                };
                Ok(InstallOutcome::Refused(message))
            }
            _ => Ok(InstallOutcome::Unknown(INSTALL_UNKNOWN)),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Change {
    Enable,
    Disable,
    Remove,
    Restore(String),
}

impl Change {
    fn body(&self, id: &str) -> Value {
        let (key, value) = match self {
            Self::Enable => ("state", "enabled".into()),
            Self::Disable => ("state", "disabled".into()),
            Self::Remove => ("remove", true.into()),
            Self::Restore(entity) => (
                "restore",
                object([("contribution", entity.as_str().into())]),
            ),
        };
        object([("id", id.into()), (key, value)])
    }

    fn matches(&self, plugin: &Plugin) -> bool {
        match self {
            Self::Enable => plugin.state == PluginState::Enabled,
            Self::Disable => plugin.state == PluginState::Disabled,
            Self::Remove => matches!(plugin.state, PluginState::Enabled | PluginState::Disabled),
            Self::Restore(entity) => plugin
                .contributions
                .iter()
                .any(|c| c.entity.as_deref() == Some(entity.as_str()) && !c.edited),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum EditOutcome {
    Applied(Plugin),
    Refused { message: &'static str, gone: bool },
    Unknown(&'static str),
}

struct Edit {
    plugin: Plugin,
    change: Change,
}

impl Request for Edit {
    type Output = EditOutcome;
    fn writes(&self) -> bool {
        true
    }

    fn run(self, client: &Client, session: &Session) -> navigation::Result<Self::Output> {
        if self.plugin.id.trim().is_empty()
            || matches!(&self.change, Change::Restore(key) if key.trim().is_empty())
        {
            return Ok(EditOutcome::Refused {
                message: "Plugin change rejected. Refresh and try again.",
                gone: false,
            });
        }
        let request =
            HttpRequest::post(format!("{}/api/actions/edit_plugin", session.link.endpoint))
                .header("X-API-Key", &session.link.key)
                .header("Content-Type", "application/json")
                .timeout(Duration::from_secs(15))
                .body(self.change.body(&self.plugin.id).to_string().into_bytes());
        let Ok(response) = crate::transport::send(client, &request) else {
            return Ok(EditOutcome::Unknown(EDIT_UNKNOWN));
        };
        let status = response.status();
        match status {
            401 | 403 => {
                return Ok(EditOutcome::Refused {
                    message: UNAVAILABLE,
                    gone: false,
                });
            }
            400 => {
                return Ok(EditOutcome::Refused {
                    message: "Plugin change rejected. Refresh and try again.",
                    gone: false,
                });
            }
            200 | 422 => {}
            _ => return Ok(EditOutcome::Unknown(EDIT_UNKNOWN)),
        }
        let Ok(bytes) = response.read_to_end_limited(8 * 1024 * 1024) else {
            return Ok(EditOutcome::Unknown(EDIT_UNKNOWN));
        };
        let Some(root) = std::str::from_utf8(&bytes).ok().and_then(json) else {
            return Ok(EditOutcome::Unknown(EDIT_UNKNOWN));
        };
        match (status, root.get("ok").and_then(Value::as_bool)) {
            (200, Some(true)) => {
                let valid = root.get("data").and_then(|data| {
                    let rows = Value::Array(vec![data.clone()]);
                    let plugin = parse_plugins(&rows).ok()?.into_iter().next()?;
                    if plugin.id != self.plugin.id
                        || plugin.name != self.plugin.name
                        || plugin.team_id != self.plugin.team_id
                        || !self.change.matches(&plugin)
                    {
                        return None;
                    }
                    Some(plugin)
                });
                Ok(match valid {
                    Some(plugin) => EditOutcome::Applied(plugin),
                    None => EditOutcome::Unknown(EDIT_UNKNOWN),
                })
            }
            (422, Some(false)) => {
                let Some(problems) = root.get("problems").and_then(Value::as_array) else {
                    return Ok(EditOutcome::Unknown(EDIT_UNKNOWN));
                };
                if problems.is_empty() || !problems.iter().all(|p| string(p, "code").is_some()) {
                    return Ok(EditOutcome::Unknown(EDIT_UNKNOWN));
                }
                let has = |code| problems.iter().any(|p| string(p, "code") == Some(code));
                let (message, gone) = if has("no_person") {
                    (UNAVAILABLE, false)
                } else if has("unknown_plugin") {
                    ("Plugin was not found. Refresh and try again.", true)
                } else if has("plugin_removed") {
                    ("Plugin was already removed. Refresh and try again.", false)
                } else if has("unknown_contribution") {
                    ("Contribution was not found. Refresh and try again.", false)
                } else if has("no_install_path") {
                    (
                        "Plugin cannot restore files. Reinstall to enable restore.",
                        false,
                    )
                } else if has("source_not_found") {
                    (
                        "Plugin source file was not found. Reinstall to restore.",
                        false,
                    )
                } else if has("restore_failed") {
                    (
                        "Could not restore contribution. Refresh and try again.",
                        false,
                    )
                } else {
                    ("Plugin change rejected. Refresh and try again.", false)
                };
                Ok(EditOutcome::Refused { message, gone })
            }
            _ => Ok(EditOutcome::Unknown(EDIT_UNKNOWN)),
        }
    }
}

struct EditTarget {
    plugin: Plugin,
    change: Change,
    from_removed: bool,
}

enum InstallTarget {
    Bundled(String, String),
    External(SourceKind, String, String),
}

#[derive(Default)]
pub struct Panel {
    pub(crate) query: TextEdit,
    source_address: TextEdit,
    source_kind: SourceKind,
    pending: Option<Pending<Catalog>>,
    /// The words the catalogue was read for.
    asked: String,
    again: navigation::Again<Catalog>,
    editing: Option<Pending<EditOutcome>>,
    editing_target: Option<EditTarget>,
    removed: Option<Plugin>,
    uncertain_edits: HashSet<(String, String)>,
    installing: Option<Pending<InstallOutcome>>,
    installing_target: Option<InstallTarget>,
    uncertain: HashSet<(String, String)>,
    uncertain_sources: HashSet<(SourceKind, String, String)>,
    teams: Vec<Team>,
    selected_team: Option<String>,
    /// The team the address names, until the catalogue says which that is.
    wanted_team: Option<String>,
    rows: Vec<Plugin>,
    notice: Option<&'static str>,
}

impl Panel {
    pub(crate) fn reread(&mut self) {
        self.again.ask();
    }

    fn preediting(&self) -> bool {
        self.query.preedit().is_some() || self.source_address.preedit().is_some()
    }

    pub(crate) fn want_team(&mut self, name: Option<String>) {
        self.wanted_team = name;
    }

    fn selected_team_id(&self) -> Option<&str> {
        let team_id = self.selected_team.as_deref()?;
        self.teams
            .iter()
            .any(|team| team.id == team_id)
            .then_some(team_id)
    }

    fn is_source_uncertain(&self) -> bool {
        self.selected_team_id().is_some_and(|team| {
            self.uncertain_sources.contains(&(
                self.source_kind,
                self.source_address.text.trim().to_owned(),
                team.to_owned(),
            ))
        })
    }

    fn can_install_source(&self) -> bool {
        self.pending.is_none()
            && self.installing.is_none()
            && self.editing.is_none()
            && self.selected_team_id().is_some()
            && !self.is_source_uncertain()
    }

    fn finish_install(&mut self, target: Option<InstallTarget>, ok: bool) {
        match (target, ok) {
            (Some(InstallTarget::Bundled(id, team)), true) => {
                self.uncertain.remove(&(id, team));
            }
            (Some(InstallTarget::Bundled(id, team)), false) => {
                self.uncertain.insert((id, team));
            }
            (Some(InstallTarget::External(kind, addr, team)), true) => {
                self.uncertain_sources.remove(&(kind, addr.clone(), team));
                if self.source_address.preedit().is_none()
                    && self.source_address.text.trim() == addr
                {
                    self.source_address = TextEdit::default();
                }
            }
            (Some(InstallTarget::External(kind, addr, team)), false) => {
                self.uncertain_sources.insert((kind, addr, team));
            }
            (None, _) => {}
        }
    }

    fn is_installed_for(&self, name: &str, team_id: &str) -> bool {
        self.rows.iter().any(|plugin| {
            plugin.state != PluginState::Available
                && plugin.name == name
                && plugin.team_id.as_deref() == Some(team_id)
        })
    }

    fn is_edit_uncertain(&self, id: &str) -> bool {
        self.uncertain_edits
            .iter()
            .any(|(plugin_id, _)| plugin_id == id)
    }

    fn can_install(&self, plugin: &Plugin) -> Option<&str> {
        if plugin.state != PluginState::Available
            || self.installing.is_some()
            || self.editing.is_some()
        {
            return None;
        }
        let team_id = self.selected_team.as_deref()?;
        if !self.teams.iter().any(|team| team.id == team_id)
            || self.is_installed_for(&plugin.id, team_id)
            || self
                .uncertain
                .contains(&(plugin.id.clone(), team_id.to_owned()))
        {
            return None;
        }
        Some(team_id)
    }
}

impl State {
    fn dispatch_plugin_search(&mut self, clear_rows: bool) {
        self.navigation.plugins.pending = None;
        if clear_rows {
            self.navigation.plugins.rows.clear();
        }
        self.navigation.plugins.notice = None;
        self.navigation.plugins.again = Default::default();
        if let (Ok(session), Some(commands)) = (&self.status, &self.commands) {
            let asked = self.navigation.plugins.query.text.clone();
            self.navigation.plugins.asked.clone_from(&asked);
            self.navigation.plugins.pending =
                navigation::dispatch(commands, session, Search(asked));
        }
        if self.navigation.plugins.pending.is_none() {
            self.navigation.plugins.notice = Some(UNAVAILABLE);
        }
    }

    fn plugins_active(&mut self) -> bool {
        if self.navigation.destination != Destination::Plugins {
            return false;
        }
        if !self.navigation.same_session(&self.status) {
            self.suspend_screens();
            return false;
        }
        true
    }

    pub fn refresh_plugins(&mut self) {
        if !self.plugins_active()
            || self.navigation.plugins.preediting()
            || self.navigation.plugins.installing.is_some()
            || self.navigation.plugins.editing.is_some()
        {
            return;
        }
        self.dispatch_plugin_search(true);
    }

    pub fn select_plugin_team(&mut self, team_id: String) {
        if !self.plugins_active() {
            return;
        }
        let panel = &mut self.navigation.plugins;
        if panel.preediting()
            || panel.installing.is_some()
            || panel.editing.is_some()
            || !panel.teams.iter().any(|team| team.id == team_id)
        {
            return;
        }
        panel.selected_team = Some(team_id);
    }

    fn select_plugin_source_kind(&mut self, kind: SourceKind) {
        if !self.plugins_active() {
            return;
        }
        let panel = &mut self.navigation.plugins;
        if !panel.preediting() && panel.installing.is_none() && panel.editing.is_none() {
            panel.source_kind = kind;
        }
    }

    fn install_plugin_source(&mut self) {
        if !self.plugins_active() {
            return;
        }
        let panel = &self.navigation.plugins;
        if panel.preediting()
            || panel.pending.is_some()
            || panel.installing.is_some()
            || panel.editing.is_some()
        {
            return;
        }
        let address = panel.source_address.text.trim().to_owned();
        if address.is_empty() {
            self.navigation.plugins.notice = Some("Say where the plugin is.");
            return;
        }
        let Some(team) = panel.selected_team_id().map(str::to_owned) else {
            self.navigation.plugins.notice = Some("Pick a team to install the plugin for.");
            return;
        };
        if panel.is_source_uncertain() {
            return;
        }
        let kind = panel.source_kind;
        let req = Install {
            source: InstallSource::External(kind, address.clone()),
            team: team.clone(),
        };
        let target = InstallTarget::External(kind, address, team);
        self.dispatch_install(req, target);
    }

    fn dispatch_install(&mut self, request: Install, target: InstallTarget) {
        let pending = match (&self.status, &self.commands) {
            (Ok(session), Some(commands)) => navigation::dispatch(commands, session, request),
            _ => None,
        };
        let panel = &mut self.navigation.plugins;
        if let Some(pending) = pending {
            panel.installing = Some(pending);
            panel.installing_target = Some(target);
            panel.notice = None;
        } else {
            panel.notice = Some(UNAVAILABLE);
        }
    }

    pub fn install_plugin(&mut self, id: String) {
        if !self.plugins_active() || self.navigation.plugins.preediting() {
            return;
        }
        let team = {
            let panel = &self.navigation.plugins;
            let Some(plugin) = panel.rows.iter().find(|plugin| plugin.id == id) else {
                return;
            };
            let Some(team_id) = panel.can_install(plugin) else {
                return;
            };
            team_id.to_owned()
        };
        let req = Install {
            source: InstallSource::Bundled(id.clone()),
            team: team.clone(),
        };
        self.dispatch_install(req, InstallTarget::Bundled(id, team));
    }

    fn mark_edit_uncertain(&mut self, target: Option<EditTarget>, message: &'static str) {
        let panel = &mut self.navigation.plugins;
        if let Some(target) = target {
            panel
                .uncertain_edits
                .insert((target.plugin.id.clone(), target.plugin.name.clone()));
            if (matches!(target.change, Change::Remove) || target.from_removed)
                && let Some(team) = target.plugin.team_id
            {
                panel.uncertain.insert((target.plugin.name, team));
            }
        }
        panel.notice = Some(message);
    }

    fn change_plugin(&mut self, id: String, change: Change) {
        if !self.plugins_active() {
            return;
        }
        let panel = &self.navigation.plugins;
        if panel.pending.is_some()
            || panel.installing.is_some()
            || panel.editing.is_some()
            || panel.preediting()
        {
            return;
        }
        let (plugin, from_removed) = if let Some(plugin) = panel
            .rows
            .iter()
            .find(|p| p.id == id && p.state != PluginState::Available)
        {
            (plugin, false)
        } else if let Some(plugin) = panel
            .removed
            .as_ref()
            .filter(|p| p.id == id && p.state != PluginState::Available)
        {
            (plugin, true)
        } else {
            return;
        };
        if panel.is_edit_uncertain(&plugin.id) {
            return;
        }
        let allowed = if from_removed {
            matches!(
                (&change, plugin.state),
                (Change::Enable, PluginState::Enabled) | (Change::Disable, PluginState::Disabled)
            )
        } else {
            match &change {
                Change::Enable => plugin.state == PluginState::Disabled,
                Change::Disable => plugin.state == PluginState::Enabled,
                Change::Remove => true,
                Change::Restore(entity) => plugin
                    .contributions
                    .iter()
                    .any(|c| c.edited && c.entity.as_deref() == Some(entity.as_str())),
            }
        };
        if !allowed {
            return;
        }
        let plugin = plugin.clone();
        let pending = match (&self.status, &self.commands) {
            (Ok(session), Some(commands)) => navigation::dispatch(
                commands,
                session,
                Edit {
                    plugin: plugin.clone(),
                    change: change.clone(),
                },
            ),
            _ => None,
        };
        let panel = &mut self.navigation.plugins;
        if let Some(pending) = pending {
            panel.pending = None;
            panel.editing = Some(pending);
            panel.editing_target = Some(EditTarget {
                plugin,
                change,
                from_removed,
            });
            panel.notice = None;
        } else {
            panel.notice = Some(UNAVAILABLE);
        }
    }

    pub fn poll_plugins(&mut self) -> bool {
        if self.navigation.destination != Destination::Plugins {
            return false;
        }
        if !self.navigation.same_session(&self.status) {
            self.suspend_screens();
            return true;
        }
        let p = &mut self.navigation.plugins;
        if p.pending.is_some() || p.installing.is_some() || p.editing.is_some() {
            p.again.put_off();
        }
        if let Some(result) = Pending::poll(&mut self.navigation.plugins.editing, EDIT_UNKNOWN) {
            let target = self.navigation.plugins.editing_target.take();
            match result {
                Ok(EditOutcome::Applied(updated)) => {
                    if let Some(target) = target {
                        self.navigation
                            .plugins
                            .uncertain_edits
                            .remove(&(target.plugin.id.clone(), target.plugin.name.clone()));
                        if let Some(team) = &target.plugin.team_id {
                            self.navigation
                                .plugins
                                .uncertain
                                .remove(&(target.plugin.name.clone(), team.clone()));
                        }
                        if matches!(target.change, Change::Remove) {
                            self.navigation.plugins.removed = Some(updated);
                        } else if target.from_removed {
                            self.navigation.plugins.removed = None;
                        }
                    }
                    self.dispatch_plugin_search(true);
                    if self.navigation.plugins.pending.is_none() {
                        self.navigation.plugins.notice =
                            Some("Plugin updated. Refresh to confirm status.");
                    }
                }
                Ok(EditOutcome::Refused { message, gone }) => {
                    if gone && target.as_ref().is_some_and(|t| t.from_removed) {
                        self.navigation.plugins.removed = None;
                    }
                    self.navigation.plugins.notice = Some(message);
                }
                Ok(EditOutcome::Unknown(message)) => {
                    self.mark_edit_uncertain(target, message);
                }
                Err(WORKSPACE_UNAVAILABLE) => {
                    self.navigation.plugins.notice = Some(WORKSPACE_UNAVAILABLE);
                }
                Err(_) => {
                    self.mark_edit_uncertain(target, EDIT_UNKNOWN);
                }
            }
            return true;
        }
        if let Some(result) =
            Pending::poll(&mut self.navigation.plugins.installing, INSTALL_UNKNOWN)
        {
            let target = self.navigation.plugins.installing_target.take();
            match result {
                Ok(InstallOutcome::Installed { .. }) => {
                    self.navigation.plugins.finish_install(target, true);
                    self.dispatch_plugin_search(false);
                    if self.navigation.plugins.pending.is_none() {
                        self.navigation.plugins.notice =
                            Some("Plugin installed. Refresh to confirm status.");
                    }
                }
                Ok(InstallOutcome::Refused(message)) => {
                    self.navigation.plugins.notice = Some(message);
                }
                Ok(InstallOutcome::Unknown(message)) => {
                    self.navigation.plugins.finish_install(target, false);
                    self.navigation.plugins.notice = Some(message);
                }
                Err(WORKSPACE_UNAVAILABLE) => {
                    self.navigation.plugins.notice = Some(WORKSPACE_UNAVAILABLE);
                }
                Err(_) => {
                    self.navigation.plugins.finish_install(target, false);
                    self.navigation.plugins.notice = Some(INSTALL_UNKNOWN);
                }
            }
            return true;
        }
        let panel = &mut self.navigation.plugins;
        let result = match Pending::poll(&mut panel.pending, UNAVAILABLE) {
            Some(result) => result,
            // What changed elsewhere. A read that fails leaves what is shown.
            None => {
                let (Ok(session), Some(commands)) = (&self.status, &self.commands) else {
                    return false;
                };
                if panel.pending.is_some() || panel.installing.is_some() || panel.editing.is_some()
                {
                    return false;
                }
                let asked = &panel.asked;
                match panel
                    .again
                    .poll(commands, session, || Search(asked.clone()))
                {
                    Some(Ok(catalog))
                        if catalog.teams != panel.teams || catalog.plugins != panel.rows =>
                    {
                        Ok(catalog)
                    }
                    _ => return false,
                }
            }
        };
        match result {
            Ok(catalog) => {
                let panel = &mut self.navigation.plugins;
                panel.teams = catalog.teams;
                if let Some(name) = panel.wanted_team.take()
                    && let Some(team) = panel.teams.iter().find(|team| team.name == name)
                {
                    panel.selected_team = Some(team.id.clone());
                }
                let keep_selected = panel
                    .selected_team
                    .as_deref()
                    .is_some_and(|id| panel.teams.iter().any(|team| team.id == id));
                if !keep_selected {
                    panel.selected_team = panel.teams.first().map(|team| team.id.clone());
                }
                panel.rows = catalog.plugins;
                if panel.removed.as_ref().is_some_and(|removed| {
                    panel
                        .rows
                        .iter()
                        .any(|row| row.id == removed.id && row.state != PluginState::Available)
                }) {
                    panel.removed = None;
                }
                if catalog.query.is_empty() {
                    panel.uncertain.clear();
                    panel.uncertain_sources.clear();
                    panel.uncertain_edits.clear();
                } else {
                    let needle = catalog.query.to_lowercase();
                    panel
                        .uncertain
                        .retain(|(name, _)| !name.to_lowercase().contains(&needle));
                    panel.uncertain_edits.retain(|(id, name)| {
                        !id.to_lowercase().contains(&needle)
                            && !name.to_lowercase().contains(&needle)
                    });
                }
                panel.notice = None;
            }
            Err(message) => self.navigation.plugins.notice = Some(message),
        }
        true
    }
}

pub fn view(state: &State, base: El) -> El {
    let panel = &state.navigation.plugins;
    let ink = Color::srgb(INK);
    let muted = Color::srgb(MUTED);
    let mut rows = col().gap(7.).w_full();
    for plugin in &panel.rows {
        let mut item = col().gap(4.).w_full().child(
            text(plugin.display(&panel.teams))
                .key(format!("plugin-{}", plugin.id))
                .color(ink)
                .wrap(),
        );
        if panel.can_install(plugin).is_some() {
            let id = plugin.id.clone();
            item = item.child(
                accent(format!("install-{}", plugin.id), "Install bundled")
                    .on_press(move |s: &mut State| s.install_plugin(id.clone())),
            );
        }
        if plugin.state != PluginState::Available
            && panel.pending.is_none()
            && panel.installing.is_none()
            && panel.editing.is_none()
            && !panel.is_edit_uncertain(&plugin.id)
        {
            for (label, change) in [
                (
                    if plugin.state == PluginState::Enabled {
                        "Disable"
                    } else {
                        "Enable"
                    },
                    if plugin.state == PluginState::Enabled {
                        Change::Disable
                    } else {
                        Change::Enable
                    },
                ),
                ("Remove", Change::Remove),
            ] {
                let id = plugin.id.clone();
                item = item
                    .child(button(format!("{label}-{}", plugin.id), label).on_press(
                        move |s: &mut State| s.change_plugin(id.clone(), change.clone()),
                    ));
            }
            for contribution in &plugin.contributions {
                if let Some(entity) = contribution.entity.as_ref().filter(|_| contribution.edited) {
                    let id = plugin.id.clone();
                    let entity = entity.clone();
                    item = item.child(
                        button(
                            format!("restore-{}-{entity}", plugin.id),
                            &format!("Restore {}", contribution.label),
                        )
                        .on_press(move |s: &mut State| {
                            s.change_plugin(id.clone(), Change::Restore(entity.clone()))
                        }),
                    );
                }
            }
        }
        rows = rows.child(item);
    }
    if let Some(plugin) = panel.removed.as_ref().filter(|removed| {
        panel.pending.is_none()
            && panel.installing.is_none()
            && panel.editing.is_none()
            && !panel.is_edit_uncertain(&removed.id)
            && !panel
                .rows
                .iter()
                .any(|row| row.id == removed.id && row.state != PluginState::Available)
    }) {
        let id = plugin.id.clone();
        let undo = if plugin.state == PluginState::Disabled {
            Change::Disable
        } else {
            Change::Enable
        };
        rows = rows.child(
            button(
                "plugin-undo-remove",
                &format!("Undo remove {}", words::plugin_name(&plugin.name)),
            )
            .on_press(move |s: &mut State| s.change_plugin(id.clone(), undo.clone())),
        );
    }
    let mut page = base
        .on_key_preview(|s: &mut State, event, tx| {
            if matches!(event.key, Key::Escape)
                && event.mods == Mods::default()
                && !s.navigation.plugins.preediting()
            {
                s.close_screen(tx);
                true
            } else {
                false
            }
        })
        .child(button("plugins-back", "Back").on_press(State::close_screen))
        .child(text("Plugins").font(TextStyle::new(19., 650.)).color(ink))
        .child(
            row()
                .gap(8.)
                .child(
                    input(&panel.query, "plugins-query", "Search plugins")
                        .on_edit(|s: &mut State| &mut s.navigation.plugins.query)
                        .on_submit(|s: &mut State, _: &mut Tx| s.refresh_plugins()),
                )
                .child(
                    button("plugins-search", "Search")
                        .on_press(|s: &mut State| s.refresh_plugins()),
                ),
        );
    if panel.teams.len() == 1 {
        page = page.child(
            text(format!("Team: {}", panel.teams[0].name))
                .key("plugins-team-active")
                .color(muted),
        );
    } else if panel.teams.len() > 1 {
        let mut picker = row()
            .key("plugins-teams")
            .gap(6.)
            .child(text("Team:").color(muted));
        for team in &panel.teams {
            let selected = panel.selected_team.as_deref() == Some(team.id.as_str());
            let label = if selected {
                format!("{} (selected)", team.name)
            } else {
                team.name.clone()
            };
            let team_id = team.id.clone();
            picker = picker.child(
                button(format!("plugins-team-{}", team.id), &label)
                    .press_on_return()
                    .on_press(move |s: &mut State| s.select_plugin_team(team_id.clone())),
            );
        }
        page = page.child(picker);
    }
    let mut sources = row().key("plugins-source-kinds").gap(6.);
    for (index, kind) in SourceKind::ALL.into_iter().enumerate() {
        let label = kind.meta()[2];
        let label = if panel.source_kind == kind {
            format!("{label} (selected)")
        } else {
            label.to_owned()
        };
        sources = sources.child(
            button(format!("plugins-source-{index}"), &label)
                .press_on_return()
                .on_press(move |s: &mut State| s.select_plugin_source_kind(kind)),
        );
    }
    let [_, _, _, placeholder, hint] = panel.source_kind.meta();
    let mut source_row = row().key("plugins-source-row").gap(8.).child(
        input(&panel.source_address, "plugins-source-address", placeholder)
            .on_edit(|s: &mut State| &mut s.navigation.plugins.source_address)
            .on_submit(|s: &mut State, _: &mut Tx| s.install_plugin_source()),
    );
    if panel.can_install_source() {
        source_row = source_row.child(
            button("plugins-source-add", "Add")
                .press_on_return()
                .on_press(State::install_plugin_source),
        );
    }
    page = page
        .child(
            text("Add a plugin")
                .key("plugins-source-heading")
                .color(ink),
        )
        .child(sources)
        .child(text(hint).key("plugins-source-hint").color(muted).wrap())
        .child(source_row);
    if panel.editing.is_some() {
        page = page.child(text("Updating plugin…").color(muted));
    } else if panel.installing.is_some() {
        page = page.child(text("Installing plugin…").color(muted));
    } else if let Some(message) = panel.notice {
        page = page.child(text(message).color(muted).wrap());
        if panel.pending.is_none() {
            page = page.child(
                button("plugins-retry", "Retry").on_press(|s: &mut State| s.refresh_plugins()),
            );
        }
    } else if panel.pending.is_some() {
        page = page.child(text("Loading plugins…").color(muted));
    } else if panel.rows.is_empty() {
        page = page.child(text("No plugins found").color(muted));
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

    #[test]
    fn source_install_contract_uncertainty_team_keyboard_and_guards() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let s = session("ws-1", "u-ada", listener.local_addr().unwrap().port());
        let cases = [
            (SourceKind::Git, "url", "https://host/repo"),
            (SourceKind::Folder, "path", "/plugins/a"),
            (SourceKind::Zip, "path", "/plugins/a.zip"),
        ];
        let teams_body = open_user_body(
            "u-ada",
            r#"[{"id":"team-a","name":"Team A"},{"id":"team-b","name":"Team B"}]"#,
        );
        let teams_reply = teams_body.clone();
        let server = thread::spawn(move || {
            for (kind, _, addr) in cases {
                let (mut stream, _) = listener.accept().unwrap();
                let req = read_http_request(&mut stream);
                assert!(req.starts_with("POST /api/actions/edit_plugin "));
                assert_eq!(request_body(&req), source_body(kind, addr, "team-b"));
                let body = format!(
                    r#"{{"ok":true,"data":{{"id":"m@team-b","name":"m","state":"enabled","scope":{{"kind":"team","teamId":"team-b"}},"source":{{"kind":"{}","address":"{addr}","found":true}}}}}}"#,
                    kind.meta()[0]
                );
                write_http(&mut stream, "200 OK", &body);
            }
            let avail = r#"{"ok":true,"data":[{"id":"d","name":"d","version":"1","state":"available","adds":[]}]}"#;
            for (status, body) in [
                (
                    "200 OK",
                    r#"{"ok":true,"data":{"id":"p@team-b","name":"p","state":"enabled","scope":{"kind":"team","teamId":"team-b"}}}"#,
                ),
                (
                    "200 OK",
                    r#"{"ok":true,"data":{"id":"p@team-b","name":"p","state":"enabled","scope":{"kind":"team","teamId":"team-b"},"source":{"kind":"git","address":"https://other/repo","found":true}}}"#,
                ),
                (
                    "422 Unprocessable Entity",
                    r#"{"ok":false,"problems":[{"code":"install_failed","message":"Clone failed"}]}"#,
                ),
                ("500 Internal Server Error", ""),
                ("200 OK", teams_reply.as_str()),
                ("200 OK", r#"{"ok":true,"data":[]}"#),
                ("200 OK", teams_reply.as_str()),
                ("200 OK", avail),
                (
                    "200 OK",
                    r#"{"ok":true,"data":{"id":"p@team-b","name":"p","version":"1","description":null,"state":"enabled","scope":{"kind":"team","teamId":"team-b"},"source":{"kind":"zip","address":"/plugins/p.zip","found":true},"contributions":[]}}"#,
                ),
            ] {
                let (mut stream, _) = listener.accept().unwrap();
                let req = read_http_request(&mut stream);
                if body.contains("p.zip") {
                    assert_eq!(
                        request_body(&req),
                        source_body(SourceKind::Zip, "/plugins/p.zip", "team-b")
                    );
                }
                write_http(&mut stream, status, body);
            }
        });
        let client =
            Client::with_config(rune_http::ClientConfig::new().proxy(rune_http::ProxyConfig::None));
        let run_ext = |kind, addr: String| {
            Install {
                source: InstallSource::External(kind, addr),
                team: "team-b".into(),
            }
            .run(&client, &s)
        };
        for (kind, key, addr) in cases {
            let body = source_body(kind, addr, "team-b");
            let src = body.get("source").unwrap();
            assert_eq!(string(src, "kind"), Some(kind.meta()[0]));
            assert_eq!(string(src, key), Some(addr));
            assert_eq!(string(src.get("scope").unwrap(), "teamId"), Some("team-b"));
            assert!(src.get("name").is_none());
            assert_eq!(
                run_ext(kind, format!(" {addr} ")),
                Ok(InstallOutcome::Installed {
                    id: "m@team-b".into()
                })
            );
        }
        // Missing/mismatched `source` on 200 -> Unknown; 422 install_failed -> Refused without "bundled".
        for _ in 0..2 {
            assert_eq!(
                run_ext(SourceKind::Git, "https://host/repo".into()),
                Ok(InstallOutcome::Unknown(INSTALL_UNKNOWN))
            );
        }
        assert!(
            matches!(run_ext(SourceKind::Git, "https://host/repo".into()), Ok(InstallOutcome::Refused(m)) if !m.contains("bundled"))
        );

        let (commands, jobs) = mpsc::channel();
        let mut rt = Runtime::new(
            state_with(PathBuf::new(), Ok(s.clone()), commands, Default::default()),
            crate::view,
            (720., 580.),
            Env::new(false, 2.),
        );
        let press = |rt: &mut Runtime<State>, key: &'static str| {
            let enter = KeyEvent {
                key: Key::Enter,
                mods: Mods::default(),
            };
            rt.update(|_, tx| tx.focus(key, false));
            rt.frame(1. / 60.);
            rt.key(enter.clone());
            rt.key_up(enter);
            rt.frame(1. / 60.);
        };
        let run_job = |rt: &mut Runtime<State>, ok: bool| {
            let Command::Screen(_, job) = jobs.try_recv().unwrap() else {
                panic!()
            };
            job(&client, &s, &|| ok);
            rt.update(|st, tx| assert!(st.poll_screen(tx)));
            rt.frame(1. / 60.);
        };
        rt.update(|st, tx| st.open_plugins(tx));
        let _ = jobs.try_recv().unwrap();
        rt.update(|st, _| {
            st.navigation.plugins.pending = None;
            st.install_plugin_source();
        });
        assert_eq!(
            rt.state.navigation.plugins.notice,
            Some("Say where the plugin is.")
        );
        rt.update(|st, _| {
            st.navigation.plugins.source_address = TextEdit::new("https://host/repo");
            st.install_plugin_source();
        });
        assert_eq!(
            rt.state.navigation.plugins.notice,
            Some("Pick a team to install the plugin for.")
        );
        assert!(jobs.try_recv().is_err());

        rt.update(|st, _| {
            let p = &mut st.navigation.plugins;
            p.teams =
                parse_teams(json(&teams_body).unwrap().get("data").unwrap(), "u-ada").unwrap();
            p.selected_team = Some("team-a".into());
            p.notice = None;
        });
        rt.frame(1. / 60.);
        let rect = |k| {
            rt.elements()
                .into_iter()
                .find(|e| e.key.as_deref() == Some(k))
                .unwrap()
                .rect
        };
        let (ar, br) = (rect("plugins-source-address"), rect("plugins-source-add"));
        assert!(ar[2] >= 200. && br[2] >= 30. && br[0] + br[2] <= 720.);

        // Pre-check WORKSPACE_UNAVAILABLE allows retry; duplicate in-flight submit is ignored.
        rt.update(|st, _| {
            st.install_plugin_source();
            st.install_plugin_source();
        });
        run_job(&mut rt, false);
        assert!(jobs.try_recv().is_err());
        assert_eq!(
            rt.state.navigation.plugins.notice,
            Some(WORKSPACE_UNAVAILABLE)
        );
        assert!(has_key(&rt, "plugins-source-add"));

        // 500 -> Unknown blocks (Git, url, team-a), NOT team-b or Folder; filtered search keeps it; full refresh clears it.
        rt.update(|st, _| st.install_plugin_source());
        run_job(&mut rt, true);
        assert!(!has_key(&rt, "plugins-source-add"));
        rt.update(|st, _| st.install_plugin_source());
        assert!(jobs.try_recv().is_err());
        for (btn, expect) in [
            ("plugins-team-team-b", true),
            ("plugins-team-team-a", false),
            ("plugins-source-1", true),
            ("plugins-source-0", false),
        ] {
            press(&mut rt, btn);
            assert_eq!(has_key(&rt, "plugins-source-add"), expect);
        }
        for (q, expect) in [("repo", false), ("", true)] {
            rt.update(|st, _| {
                st.navigation.plugins.query = TextEdit::new(q);
                st.refresh_plugins();
            });
            run_job(&mut rt, true);
            assert_eq!(has_key(&rt, "plugins-source-add"), expect);
        }

        // In-flight edit hides Add & blocks kind switch; source_address preedit blocks all actions & Escape.
        let (etx, _erx) = mpsc::channel();
        let inst = parse_plugins(&json(r#"[{"id":"p@team-a","name":"p","version":"1","state":"enabled","scope":{"kind":"team","teamId":"team-a"},"contributions":[]}]"#).unwrap()).unwrap().pop().unwrap();
        let edit = Edit {
            plugin: inst,
            change: Change::Disable,
        };
        rt.update(|st, _| st.navigation.plugins.editing = navigation::dispatch(&etx, &s, edit));
        rt.frame(1. / 60.);
        assert!(!has_key(&rt, "plugins-source-add"));
        press(&mut rt, "plugins-source-1");
        assert_eq!(rt.state.navigation.plugins.source_kind, SourceKind::Git);
        rt.update(|st, tx| {
            let p = &mut st.navigation.plugins;
            p.editing = None;
            p.query = TextEdit::new("keep-filter");
            p.source_address = TextEdit::default();
            tx.focus("plugins-source-address", false);
        });
        rt.frame(1. / 60.);
        rt.ime(Ime::Preedit("あ".into(), Some((0, 3)), Vec::new()));
        rt.frame(1. / 60.);
        assert!(rt.state.navigation.plugins.preediting());
        rt.update(|st, _| {
            st.install_plugin_source();
            st.refresh_plugins();
            st.install_plugin("d".into());
            st.select_plugin_team("team-b".into());
            st.select_plugin_source_kind(SourceKind::Zip);
        });
        assert!(jobs.try_recv().is_err());
        assert_eq!(
            rt.state.navigation.plugins.selected_team.as_deref(),
            Some("team-a")
        );
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(1. / 60.);
        assert_eq!(rt.state.navigation.destination, Destination::Plugins);

        // Commit zip path via IME, pick team-b + Zip by keyboard, submit with Enter; query preserved, reinstall allowed.
        rt.ime(Ime::Commit("/plugins/p.zip".into()));
        rt.frame(1. / 60.);
        press(&mut rt, "plugins-team-team-b");
        press(&mut rt, "plugins-source-2");
        press(&mut rt, "plugins-source-address");
        run_job(&mut rt, true);
        let _reload = jobs.try_recv().unwrap();
        assert_eq!(rt.state.navigation.plugins.query.text, "keep-filter");
        assert!(rt.state.navigation.plugins.source_address.text.is_empty());
        rt.update(|st, _| {
            st.navigation.plugins.pending = None;
            st.navigation.plugins.source_address = TextEdit::new("/plugins/p.zip");
            st.install_plugin_source();
        });
        assert!(jobs.try_recv().is_ok());
        rt.update(|st, _| {
            st.navigation.plugins.installing = None;
            st.status = Ok(session("ws-1", "u-other", 1));
        });
        press(&mut rt, "plugins-source-1");
        assert_eq!(rt.state.navigation.destination, Destination::Home);
        server.join().unwrap();
    }

    const REAL_SEARCH_PLUGINS: &str = r#"{
  "ok": true,
  "data": [
    {
      "id": "discipline-skills",
      "name": "discipline-skills",
      "version": "1.0.0",
      "description": "Craft guidance for seven disciplines — builder, designer, product manager, QA engineer, growth, ops, facilitator.",
      "state": "available",
      "adds": [
        {"kind": "document", "label": "builder", "slot": "skill", "agent": null, "what": null},
        {"kind": "document", "label": "designer", "slot": "skill", "agent": null, "what": null},
        {"kind": "document", "label": "facilitator", "slot": "skill", "agent": null, "what": null},
        {"kind": "document", "label": "growth", "slot": "skill", "agent": null, "what": null},
        {"kind": "document", "label": "ops", "slot": "skill", "agent": null, "what": null},
        {"kind": "document", "label": "product-manager", "slot": "skill", "agent": null, "what": null},
        {"kind": "document", "label": "qa-engineer", "slot": "skill", "agent": null, "what": null}
      ]
    },
    {
      "id": "document-management",
      "name": "document-management",
      "version": "1.0.0",
      "description": "Document Librarian agent with decay, document triage, and post-task retro workflows.",
      "state": "available",
      "adds": [
        {"kind": "agent", "label": "Document Librarian", "slot": null, "agent": null, "what": null},
        {"kind": "document", "label": "document-decay", "slot": "skill", "agent": null, "what": null},
        {"kind": "document", "label": "document-triage", "slot": "skill", "agent": null, "what": null},
        {"kind": "document", "label": "post-task-retro", "slot": "skill", "agent": null, "what": null},
        {"kind": "workflow", "label": "Document Decay Sweep", "slot": null, "agent": "Document Librarian", "what": null},
        {"kind": "document", "label": "Document Decay Sweep", "slot": "prompt", "agent": "Document Librarian", "what": null},
        {"kind": "workflow", "label": "Document Triage", "slot": null, "agent": "Document Librarian", "what": null},
        {"kind": "document", "label": "Document Triage", "slot": "prompt", "agent": "Document Librarian", "what": null},
        {"kind": "workflow", "label": "Post-Task Retro", "slot": null, "agent": "Document Librarian", "what": null},
        {"kind": "document", "label": "Post-Task Retro", "slot": "prompt", "agent": "Document Librarian", "what": null}
      ]
    }
  ]
}"#;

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

    fn has_key(rt: &Runtime<State>, key: &str) -> bool {
        rt.elements()
            .iter()
            .any(|el| !el.exiting && el.key.as_deref() == Some(key))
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

    fn request_body(raw: &str) -> Value {
        let (_, body) = raw.split_once("\r\n\r\n").unwrap();
        json(body).unwrap()
    }

    fn write_http(stream: &mut std::net::TcpStream, status: &str, body: &str) {
        let _ = write!(
            stream,
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
    }

    fn open_user_body(user_id: &str, teams_json: &str) -> String {
        format!(r#"{{"ok":true,"data":{{"user":{{"id":"{user_id}","teams":{teams_json}}}}}}}"#)
    }

    #[test]
    fn lifecycle_worker_and_controls_refresh_without_duplicate_writes() {
        let (commands, jobs) = mpsc::channel();
        let current = session("ws-1", "u-ada", 1);
        let state = state_with(
            PathBuf::new(),
            Ok(current.clone()),
            commands,
            Default::default(),
        );
        let mut rt = Runtime::new(state, crate::view, (720., 580.), Env::new(false, 2.));
        rt.update(|s, tx| s.open_plugins(tx));
        let _ = jobs.try_recv().unwrap();

        let enabled_edited = json(r#"[{"id":"docs@team-1","name":"Docs","version":"1","state":"enabled","scope":{"kind":"team","teamId":"team-1"},"contributions":[{"kind":"document","label":"Guide","entityId":"doc-id","key":"doc-key","detachedAt":"today"},{"kind":"mcp_server","label":"srv","entityId":"docs/srv","key":"docs/srv","detachedAt":"today"}]}]"#).unwrap();
        let disabled_edited = json(r#"[{"id":"docs@team-1","name":"Docs","version":"1","state":"disabled","scope":{"kind":"team","teamId":"team-1"},"contributions":[{"kind":"document","label":"Guide","entityId":"doc-id","key":"doc-key","detachedAt":"today"}]}]"#).unwrap();
        let enabled_clean = json(r#"[{"id":"docs@team-1","name":"Docs","version":"1","state":"enabled","scope":{"kind":"team","teamId":"team-1"},"contributions":[{"kind":"document","label":"Guide","entityId":"doc-id","key":"doc-key","detachedAt":null}]}]"#).unwrap();

        rt.state.navigation.plugins.pending = None;
        rt.state.navigation.plugins.rows = parse_plugins(&enabled_edited).unwrap();
        rt.frame(1. / 60.);
        assert!(has_key(&rt, "Disable-docs@team-1"));
        assert!(has_key(&rt, "Remove-docs@team-1"));
        assert!(has_key(&rt, "restore-docs@team-1-doc-key"));
        assert!(!has_key(&rt, "restore-docs@team-1-docs/srv"));

        // Invalid / redundant transitions are ignored without dispatching.
        rt.update(|s, _| s.change_plugin("missing".into(), Change::Remove));
        rt.update(|s, _| s.change_plugin("docs@team-1".into(), Change::Enable));
        rt.update(|s, _| s.change_plugin("docs@team-1".into(), Change::Restore("docs/srv".into())));
        assert!(jobs.try_recv().is_err());

        let run_edit = |rt: &mut Runtime<State>,
                        change: Change,
                        reply_row: Value,
                        next_rows: Option<&Value>| {
            let expected = change.body("docs@team-1");
            rt.update(|s, _| s.change_plugin("docs@team-1".into(), change.clone()));
            rt.update(|s, _| s.change_plugin("docs@team-1".into(), Change::Remove));
            let Command::Screen(_, job) = jobs.try_recv().unwrap() else {
                panic!()
            };
            assert!(jobs.try_recv().is_err());
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let server = thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                let req = read_http_request(&mut stream);
                assert!(req.starts_with("POST /api/actions/edit_plugin "));
                assert!(req.to_lowercase().contains("x-api-key: secret"));
                assert_eq!(request_body(&req), expected);
                write_http(
                    &mut stream,
                    "200 OK",
                    &object([("ok", true.into()), ("data", reply_row)]).to_string(),
                );
            });
            let client = Client::with_config(
                rune_http::ClientConfig::new().proxy(rune_http::ProxyConfig::None),
            );
            job(&client, &session("ws-1", "u-ada", port), &|| true);
            server.join().unwrap();
            rt.update(|s, tx| assert!(s.poll_screen(tx)));
            assert!(rt.state.navigation.plugins.rows.is_empty());
            let _reload = jobs.try_recv().unwrap();
            rt.state.navigation.plugins.pending = None;
            rt.state.navigation.plugins.rows = next_rows
                .map(|v| parse_plugins(v).unwrap())
                .unwrap_or_default();
        };

        // 1. Disable enabled plugin -> switches to Enable, rejects redundant Disable.
        run_edit(
            &mut rt,
            Change::Disable,
            disabled_edited.as_array().unwrap()[0].clone(),
            Some(&disabled_edited),
        );
        rt.frame(1. / 60.);
        assert!(has_key(&rt, "Enable-docs@team-1"));
        rt.update(|s, _| s.change_plugin("docs@team-1".into(), Change::Disable));
        assert!(jobs.try_recv().is_err());

        // 2. Enable disabled plugin.
        run_edit(
            &mut rt,
            Change::Enable,
            enabled_edited.as_array().unwrap()[0].clone(),
            Some(&enabled_edited),
        );

        // 3. Restore edited contribution using declared `key`.
        run_edit(
            &mut rt,
            Change::Restore("doc-key".into()),
            enabled_clean.as_array().unwrap()[0].clone(),
            Some(&enabled_clean),
        );
        rt.frame(1. / 60.);
        assert!(!has_key(&rt, "restore-docs@team-1-doc-key"));

        // 4. Remove enabled plugin -> undo shows only after confirmation and sends state: "enabled".
        run_edit(
            &mut rt,
            Change::Remove,
            enabled_clean.as_array().unwrap()[0].clone(),
            None,
        );
        rt.frame(1. / 60.);
        assert!(has_key(&rt, "plugin-undo-remove"));
        // Removed plugin rejects Remove/Restore/Disable; only matching Undo (Enable) runs.
        rt.update(|s, _| s.change_plugin("docs@team-1".into(), Change::Remove));
        rt.update(|s, _| s.change_plugin("docs@team-1".into(), Change::Disable));
        rt.update(|s, _| s.change_plugin("docs@team-1".into(), Change::Restore("doc-key".into())));
        assert!(jobs.try_recv().is_err());

        run_edit(
            &mut rt,
            Change::Enable,
            enabled_clean.as_array().unwrap()[0].clone(),
            Some(&enabled_clean),
        );
        rt.frame(1. / 60.);
        assert!(rt.state.navigation.plugins.removed.is_none());
        assert!(!has_key(&rt, "plugin-undo-remove"));

        // 5. Remove disabled plugin -> undo restores it switched off (state: "disabled").
        rt.state.navigation.plugins.rows = parse_plugins(&disabled_edited).unwrap();
        run_edit(
            &mut rt,
            Change::Remove,
            disabled_edited.as_array().unwrap()[0].clone(),
            None,
        );
        rt.frame(1. / 60.);
        assert!(has_key(&rt, "plugin-undo-remove"));
        rt.update(|s, _| s.change_plugin("docs@team-1".into(), Change::Enable));
        assert!(jobs.try_recv().is_err());
        run_edit(
            &mut rt,
            Change::Disable,
            disabled_edited.as_array().unwrap()[0].clone(),
            Some(&disabled_edited),
        );
        assert!(rt.state.navigation.plugins.removed.is_none());
    }

    #[test]
    fn edit_refusals_uncertain_outcomes_and_auth_guards() {
        let plugin = parse_plugins(
            &json(r#"[{"id":"docs@team-1","name":"Docs","version":"1","state":"enabled","scope":{"kind":"team","teamId":"team-1"},"contributions":[{"kind":"document","label":"Guide","entityId":"doc-id","key":"doc-key","detachedAt":"today"}]}]"#).unwrap(),
        )
        .unwrap()
        .into_iter()
        .next()
        .unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let responses = [
                ("401 Unauthorized", r#"{"error":"Unauthorized"}"#),
                (
                    "403 Forbidden",
                    r#"{"ok":false,"problems":[{"code":"no_person","message":"No one"}]}"#,
                ),
                (
                    "422 Unprocessable Entity",
                    r#"{"ok":false,"problems":[{"code":"no_install_path","message":"No path"}]}"#,
                ),
                (
                    "422 Unprocessable Entity",
                    r#"{"ok":false,"problems":[{"code":"unknown_plugin","message":"Missing"}]}"#,
                ),
                (
                    "422 Unprocessable Entity",
                    r#"{"ok":false,"problems":[{"code":"plugin_removed","message":"Removed"}]}"#,
                ),
                // Wrong state on 200 for Disable -> Unknown, not Applied.
                (
                    "200 OK",
                    r#"{"ok":true,"data":{"id":"docs@team-1","name":"Docs","version":"1","state":"enabled","scope":{"kind":"team","teamId":"team-1"},"contributions":[]}}"#,
                ),
                // Still detached on 200 for Restore -> Unknown, not Applied.
                (
                    "200 OK",
                    r#"{"ok":true,"data":{"id":"docs@team-1","name":"Docs","version":"1","state":"enabled","scope":{"kind":"team","teamId":"team-1"},"contributions":[{"kind":"document","label":"Guide","entityId":"doc-id","key":"doc-key","detachedAt":"today"}]}}"#,
                ),
                ("500 Internal Server Error", ""),
            ];
            for (status, body) in responses {
                let (mut stream, _) = listener.accept().unwrap();
                let _ = read_http_request(&mut stream);
                write_http(&mut stream, status, body);
            }
        });
        let client =
            Client::with_config(rune_http::ClientConfig::new().proxy(rune_http::ProxyConfig::None));
        let http_session = session("ws-1", "u-ada", port);

        assert_eq!(
            Edit {
                plugin: plugin.clone(),
                change: Change::Disable,
            }
            .run(&client, &http_session),
            Ok(EditOutcome::Refused {
                message: UNAVAILABLE,
                gone: false,
            })
        );
        assert_eq!(
            Edit {
                plugin: plugin.clone(),
                change: Change::Disable,
            }
            .run(&client, &http_session),
            Ok(EditOutcome::Refused {
                message: UNAVAILABLE,
                gone: false,
            })
        );
        assert_eq!(
            Edit {
                plugin: plugin.clone(),
                change: Change::Restore("doc-key".into()),
            }
            .run(&client, &http_session),
            Ok(EditOutcome::Refused {
                message: "Plugin cannot restore files. Reinstall to enable restore.",
                gone: false,
            })
        );
        assert_eq!(
            Edit {
                plugin: plugin.clone(),
                change: Change::Enable,
            }
            .run(&client, &http_session),
            Ok(EditOutcome::Refused {
                message: "Plugin was not found. Refresh and try again.",
                gone: true,
            })
        );
        assert_eq!(
            Edit {
                plugin: plugin.clone(),
                change: Change::Remove,
            }
            .run(&client, &http_session),
            Ok(EditOutcome::Refused {
                message: "Plugin was already removed. Refresh and try again.",
                gone: false,
            })
        );
        assert_eq!(
            Edit {
                plugin: plugin.clone(),
                change: Change::Disable,
            }
            .run(&client, &http_session),
            Ok(EditOutcome::Unknown(EDIT_UNKNOWN))
        );
        assert_eq!(
            Edit {
                plugin: plugin.clone(),
                change: Change::Restore("doc-key".into()),
            }
            .run(&client, &http_session),
            Ok(EditOutcome::Unknown(EDIT_UNKNOWN))
        );
        assert_eq!(
            Edit {
                plugin: plugin.clone(),
                change: Change::Remove,
            }
            .run(&client, &http_session),
            Ok(EditOutcome::Unknown(EDIT_UNKNOWN))
        );
        server.join().unwrap();

        // State machine: failed Remove does not set `removed` or clear `rows`.
        let (commands, jobs) = mpsc::channel();
        let current = session("ws-1", "u-ada", 1);
        let state = state_with(
            PathBuf::new(),
            Ok(current.clone()),
            commands,
            Default::default(),
        );
        let mut rt = Runtime::new(state, crate::view, (720., 580.), Env::new(false, 2.));
        rt.update(|s, tx| s.open_plugins(tx));
        let _ = jobs.try_recv().unwrap();
        rt.state.navigation.plugins.pending = None;
        rt.state.navigation.plugins.rows = vec![plugin.clone()];

        // Pre-check auth failure does NOT mark uncertain or set removed.
        rt.update(|s, _| s.change_plugin("docs@team-1".into(), Change::Remove));
        let Command::Screen(_, pre_fail) = jobs.try_recv().unwrap() else {
            panic!()
        };
        pre_fail(&client, &current, &|| false);
        rt.update(|s, tx| assert!(s.poll_screen(tx)));
        assert_eq!(
            rt.state.navigation.plugins.notice,
            Some(WORKSPACE_UNAVAILABLE)
        );
        assert!(rt.state.navigation.plugins.removed.is_none());
        assert!(rt.state.navigation.plugins.uncertain_edits.is_empty());
        assert_eq!(rt.state.navigation.plugins.rows.len(), 1);

        // Post-check auth failure on Remove marks uncertain (both edit + install), keeps removed None.
        rt.update(|s, _| s.change_plugin("docs@team-1".into(), Change::Remove));
        let Command::Screen(_, post_fail) = jobs.try_recv().unwrap() else {
            panic!()
        };
        let checks = AtomicUsize::new(0);
        post_fail(&client, &current, &|| {
            checks.fetch_add(1, Ordering::SeqCst) == 0
        });
        rt.update(|s, tx| assert!(s.poll_screen(tx)));
        assert_eq!(rt.state.navigation.plugins.notice, Some(EDIT_UNKNOWN));
        assert!(rt.state.navigation.plugins.removed.is_none());
        assert!(rt.state.navigation.plugins.is_edit_uncertain("docs@team-1"));
        assert!(
            rt.state
                .navigation
                .plugins
                .uncertain
                .contains(&("Docs".into(), "team-1".into()))
        );
        rt.frame(1. / 60.);
        assert!(!has_key(&rt, "Remove-docs@team-1"));
        assert!(has_key(&rt, "plugins-retry"));

        // Non-matching filtered search does NOT clear uncertainty for docs@team-1.
        rt.state.navigation.plugins.query.text = "other".into();
        rt.update(|s, _| s.refresh_plugins());
        let Command::Screen(_, non_matching_search) = jobs.try_recv().unwrap() else {
            panic!()
        };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let _ = read_http_request(&mut stream);
                write_http(
                    &mut stream,
                    "200 OK",
                    &open_user_body("u-ada", r#"[{"id":"team-1","name":"Harbor"}]"#),
                );
                let (mut stream, _) = listener.accept().unwrap();
                let _ = read_http_request(&mut stream);
                write_http(&mut stream, "200 OK", r#"{"ok":true,"data":[]}"#);
            }
        });
        non_matching_search(&client, &session("ws-1", "u-ada", port), &|| true);
        rt.update(|s, tx| assert!(s.poll_screen(tx)));
        assert!(rt.state.navigation.plugins.is_edit_uncertain("docs@team-1"));

        // Full refresh clears uncertainty.
        rt.state.navigation.plugins.query.text.clear();
        rt.update(|s, _| s.refresh_plugins());
        let Command::Screen(_, full_search) = jobs.try_recv().unwrap() else {
            panic!()
        };
        full_search(&client, &session("ws-1", "u-ada", port), &|| true);
        rt.update(|s, tx| assert!(s.poll_screen(tx)));
        assert!(!rt.state.navigation.plugins.is_edit_uncertain("docs@team-1"));
        server.join().unwrap();

        // Undo refused with unknown_plugin clears stale `removed`.
        rt.state.navigation.plugins.removed = Some(plugin.clone());
        rt.update(|s, _| s.change_plugin("docs@team-1".into(), Change::Enable));
        let Command::Screen(_, undo_gone) = jobs.try_recv().unwrap() else {
            panic!()
        };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = read_http_request(&mut stream);
            write_http(
                &mut stream,
                "422 Unprocessable Entity",
                r#"{"ok":false,"problems":[{"code":"unknown_plugin","message":"Missing"}]}"#,
            );
        });
        undo_gone(&client, &session("ws-1", "u-ada", port), &|| true);
        server.join().unwrap();
        rt.update(|s, tx| assert!(s.poll_screen(tx)));
        assert!(rt.state.navigation.plugins.removed.is_none());
        assert_eq!(
            rt.state.navigation.plugins.notice,
            Some("Plugin was not found. Refresh and try again.")
        );
    }

    #[test]
    fn lifecycle_wire_uses_selected_records() {
        assert_eq!(
            Change::Disable.body("p"),
            object([("id", "p".into()), ("state", "disabled".into())])
        );
        assert_eq!(
            Change::Remove.body("p"),
            object([("id", "p".into()), ("remove", true.into())])
        );
        assert_eq!(
            Change::Restore("doc".into()).body("p"),
            object([
                ("id", "p".into()),
                ("restore", object([("contribution", "doc".into())]))
            ])
        );
    }

    #[test]
    fn real_search_contract_contributions_and_actual_install_body() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let session = session("w", "u-ada", listener.local_addr().unwrap().port());
        let server = thread::spawn(move || {
            // 1. Search with real search_plugins.json payload.
            let (mut stream, _) = listener.accept().unwrap();
            let req = read_http_request(&mut stream);
            assert!(req.starts_with("POST /api/actions/open_user "));
            assert!(req.to_lowercase().contains("x-api-key: secret"));
            assert_eq!(request_body(&req), object([]));
            write_http(
                &mut stream,
                "200 OK",
                &open_user_body(
                    "u-ada",
                    r#"[{"id":"team-7111fa87","name":"Harbor Studio"}]"#,
                ),
            );

            let (mut stream, _) = listener.accept().unwrap();
            let req = read_http_request(&mut stream);
            assert!(req.starts_with("POST /api/actions/search_plugins "));
            assert!(req.to_lowercase().contains("x-api-key: secret"));
            assert_eq!(request_body(&req), object([]));
            write_http(&mut stream, "200 OK", REAL_SEARCH_PLUGINS);

            // 2. Filtered search with installed enabled/disabled + contributions + null description + duplicate.
            let (mut stream, _) = listener.accept().unwrap();
            let _ = read_http_request(&mut stream);
            write_http(
                &mut stream,
                "200 OK",
                &open_user_body(
                    "u-ada",
                    r#"[{"id":"team-1","name":"Harbor Studio"},{"id":"team-2","name":"Ops"}]"#,
                ),
            );

            let (mut stream, _) = listener.accept().unwrap();
            let req = read_http_request(&mut stream);
            assert!(req.starts_with("POST /api/actions/search_plugins "));
            assert_eq!(request_body(&req), object([("text", "doc".into())]));
            write_http(
                &mut stream,
                "200 OK",
                r#"{"ok":true,"data":[
                    {"id":"document-management@team-1","name":"document-management","version":"1.0.0","description":null,"state":"disabled","scope":{"kind":"team","teamId":"team-1"},"source":{"kind":"bundled","address":"document-management","found":true},"contributions":[
                        {"kind":"agent","entityId":"pa_lib","label":"Document Librarian","key":"pa_lib","manifestKey":"pa_lib","slot":null,"agentId":null,"detachedAt":"2026-12-23T00:00:00Z","detachedBy":"u-ada"},
                        {"kind":"workflow","entityId":"wf_1","label":"Document Triage","key":"wf_1","manifestKey":"wf_1","slot":null,"agentId":"pa_lib","detachedAt":null,"detachedBy":null},
                        {"kind":"document","entityId":"ki_1","label":"Document Triage","key":"ki_1","manifestKey":"ki_1","slot":"prompt","agentId":"pa_lib","detachedAt":null,"detachedBy":null},
                        {"kind":"mcp_server","entityId":"doc/srv","label":"docs-mcp","key":"doc/srv","manifestKey":"docs-mcp","slot":null,"agentId":null,"detachedAt":null,"detachedBy":null}
                    ]},
                    {"id":"document-management@team-1","name":"Duplicate","version":"9","description":"dup","state":"enabled","scope":{"kind":"team","teamId":"team-1"},"contributions":[]},
                    {"id":"removed@team-1","name":"Removed","version":"1","description":null,"state":"removed","scope":{"kind":"team","teamId":"team-1"},"contributions":[]}
                ]}"#,
            );

            // 3. Mismatched open_user identity is rejected before touching search_plugins.
            let (mut stream, _) = listener.accept().unwrap();
            let _ = read_http_request(&mut stream);
            write_http(
                &mut stream,
                "200 OK",
                &open_user_body("u-other", r#"[{"id":"team-9","name":"Wrong"}]"#),
            );

            // 4. Actual edit_plugin bundled install body + validated 200 PluginView.
            let (mut stream, _) = listener.accept().unwrap();
            let req = read_http_request(&mut stream);
            assert!(req.starts_with("POST /api/actions/edit_plugin "));
            assert!(req.to_lowercase().contains("x-api-key: secret"));
            assert_eq!(
                request_body(&req),
                object([(
                    "source",
                    object([
                        ("kind", "bundled".into()),
                        ("name", "discipline-skills".into()),
                        (
                            "scope",
                            object([("kind", "team".into()), ("teamId", "team-7111fa87".into())]),
                        ),
                    ]),
                )])
            );
            write_http(
                &mut stream,
                "200 OK",
                r#"{"ok":true,"data":{"id":"discipline-skills@team-7111fa87","name":"discipline-skills","version":"1.0.0","description":null,"state":"enabled","scope":{"kind":"team","teamId":"team-7111fa87"},"source":{"kind":"bundled","address":"discipline-skills","found":true},"contributions":[]}}"#,
            );

            // 5. Definite 422 unknown_team refusal.
            let (mut stream, _) = listener.accept().unwrap();
            let _ = read_http_request(&mut stream);
            write_http(
                &mut stream,
                "422 Unprocessable Entity",
                r#"{"ok":false,"problems":[{"code":"unknown_team","message":"No team"}]}"#,
            );

            // 6. Malformed 200 payload is treated as unknown outcome, not confirmed.
            let (mut stream, _) = listener.accept().unwrap();
            let _ = read_http_request(&mut stream);
            write_http(&mut stream, "200 OK", r#"{"ok":true,"data":{}}"#);
        });

        let client =
            Client::with_config(rune_http::ClientConfig::new().proxy(rune_http::ProxyConfig::None));

        // 1. Real contract decode
        let catalog = Search(String::new()).run(&client, &session).unwrap();
        assert_eq!(
            catalog.teams,
            vec![Team {
                id: "team-7111fa87".into(),
                name: "Harbor Studio".into(),
            }]
        );
        assert_eq!(catalog.plugins.len(), 2);
        let skills_text = catalog.plugins[0].display(&catalog.teams);
        assert!(skills_text.contains("Discipline skills"));
        assert!(skills_text.contains("1.0.0 · available"));
        assert!(skills_text.contains("document (skill) · builder"));
        assert!(skills_text.contains("document (skill) · qa-engineer"));
        let docs_text = catalog.plugins[1].display(&catalog.teams);
        assert!(docs_text.contains("agent · Document Librarian"));
        assert!(docs_text.contains("document (skill) · document-decay"));
        assert!(docs_text.contains("workflow · Document Decay Sweep · Document Librarian"));
        assert!(
            docs_text.contains("document (prompt) · Document Decay Sweep · Document Librarian")
        );

        // 2. Installed contributions, slot, resolved agent, detachedAt, team name, deduplication
        let filtered = Search(" doc ".into()).run(&client, &session).unwrap();
        assert_eq!(filtered.plugins.len(), 1);
        let installed_text = filtered.plugins[0].display(&filtered.teams);
        assert!(installed_text.contains("1.0.0 · disabled · Harbor Studio · bundled"));
        assert!(!installed_text.contains(" · \n"));
        assert!(installed_text.contains("agent · Document Librarian · edited"));
        assert!(installed_text.contains("workflow · Document Triage · Document Librarian"));
        assert!(
            installed_text.contains("document (prompt) · Document Triage · Document Librarian")
        );
        assert!(installed_text.contains("mcp_server · docs-mcp"));

        // 3. Mismatched open_user identity
        assert_eq!(
            Search(String::new()).run(&client, &session),
            Err(WORKSPACE_CHANGED)
        );

        // 4. Actual install body + valid 200
        assert_eq!(
            Install {
                source: InstallSource::Bundled("discipline-skills".into()),
                team: "team-7111fa87".into(),
            }
            .run(&client, &session),
            Ok(InstallOutcome::Installed {
                id: "discipline-skills@team-7111fa87".into(),
            })
        );

        // 5. Definite refusal
        assert_eq!(
            Install {
                source: InstallSource::Bundled("discipline-skills".into()),
                team: "missing".into(),
            }
            .run(&client, &session),
            Ok(InstallOutcome::Refused(
                "Selected team was not found. Refresh and try again."
            ))
        );

        // 6. Malformed 200 -> unknown outcome
        assert_eq!(
            Install {
                source: InstallSource::Bundled("discipline-skills".into()),
                team: "team-7111fa87".into(),
            }
            .run(&client, &session),
            Ok(InstallOutcome::Unknown(INSTALL_UNKNOWN))
        );

        server.join().unwrap();

        let (commands, _) = mpsc::channel();
        let mut unbound = session;
        unbound.user.clear();
        assert!(navigation::dispatch(&commands, &unbound, Search(String::new())).is_none());
    }

    #[test]
    fn install_failure_unknown_retry_and_multi_team_flows() {
        let (commands, jobs) = mpsc::channel();
        let s1 = session("ws-1", "u-ada", 1);
        let state = state_with(PathBuf::new(), Ok(s1.clone()), commands, Default::default());
        let mut rt = Runtime::new(state, crate::view, (720., 580.), Env::new(false, 2.));
        rt.frame(1. / 60.);

        rt.update(|state, tx| state.open_plugins(tx));
        rt.frame(1. / 60.);
        let Command::Screen(_, initial_job) = jobs.try_recv().unwrap() else {
            panic!()
        };

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            // 1. Initial load: two teams, discipline-skills already installed for team-a, still available for team-b.
            let (mut stream, _) = listener.accept().unwrap();
            let _ = read_http_request(&mut stream);
            write_http(
                &mut stream,
                "200 OK",
                &open_user_body(
                    "u-ada",
                    r#"[{"id":"team-a","name":"Team A"},{"id":"team-b","name":"Team B"}]"#,
                ),
            );
            let (mut stream, _) = listener.accept().unwrap();
            let _ = read_http_request(&mut stream);
            write_http(
                &mut stream,
                "200 OK",
                r#"{"ok":true,"data":[
                    {"id":"discipline-skills@team-a","name":"discipline-skills","version":"1.0.0","description":"Skills","state":"enabled","scope":{"kind":"team","teamId":"team-a"},"source":{"kind":"bundled","address":"discipline-skills","found":true},"contributions":[]},
                    {"id":"discipline-skills","name":"discipline-skills","version":"1.0.0","description":"Skills","state":"available","adds":[{"kind":"document","label":"builder","slot":"skill","agent":null,"what":null}]}
                ]}"#,
            );

            // 2. Install on team-b returns definite 422 install_failed.
            let (mut stream, _) = listener.accept().unwrap();
            let req = read_http_request(&mut stream);
            assert!(req.starts_with("POST /api/actions/edit_plugin "));
            assert_eq!(
                request_body(&req),
                object([(
                    "source",
                    object([
                        ("kind", "bundled".into()),
                        ("name", "discipline-skills".into()),
                        (
                            "scope",
                            object([("kind", "team".into()), ("teamId", "team-b".into())]),
                        ),
                    ]),
                )])
            );
            write_http(
                &mut stream,
                "422 Unprocessable Entity",
                r#"{"ok":false,"problems":[{"code":"install_failed","message":"Disk error"}]}"#,
            );

            // 3. Retry install on team-b returns 500 -> unknown outcome.
            let (mut stream, _) = listener.accept().unwrap();
            let _ = read_http_request(&mut stream);
            write_http(&mut stream, "500 Internal Server Error", "");

            // 4. Refresh after unknown outcome confirms still not installed on team-b.
            let (mut stream, _) = listener.accept().unwrap();
            let _ = read_http_request(&mut stream);
            write_http(
                &mut stream,
                "200 OK",
                &open_user_body(
                    "u-ada",
                    r#"[{"id":"team-a","name":"Team A"},{"id":"team-b","name":"Team B"}]"#,
                ),
            );
            let (mut stream, _) = listener.accept().unwrap();
            let _ = read_http_request(&mut stream);
            write_http(
                &mut stream,
                "200 OK",
                r#"{"ok":true,"data":[
                    {"id":"discipline-skills@team-a","name":"discipline-skills","version":"1.0.0","description":"Skills","state":"enabled","scope":{"kind":"team","teamId":"team-a"},"source":{"kind":"bundled","address":"discipline-skills","found":true},"contributions":[]},
                    {"id":"discipline-skills","name":"discipline-skills","version":"1.0.0","description":"Skills","state":"available","adds":[{"kind":"document","label":"builder","slot":"skill","agent":null,"what":null}]}
                ]}"#,
            );

            // 5. Retry install on team-b succeeds -> triggers automatic reload.
            let (mut stream, _) = listener.accept().unwrap();
            let _ = read_http_request(&mut stream);
            write_http(
                &mut stream,
                "200 OK",
                r#"{"ok":true,"data":{"id":"discipline-skills@team-b","name":"discipline-skills","version":"1.0.0","description":"Skills","state":"enabled","scope":{"kind":"team","teamId":"team-b"},"source":{"kind":"bundled","address":"discipline-skills","found":true},"contributions":[]}}"#,
            );

            // 6. Automatic reload after install shows both team installs and no available row.
            let (mut stream, _) = listener.accept().unwrap();
            let _ = read_http_request(&mut stream);
            write_http(
                &mut stream,
                "200 OK",
                &open_user_body(
                    "u-ada",
                    r#"[{"id":"team-a","name":"Team A"},{"id":"team-b","name":"Team B"}]"#,
                ),
            );
            let (mut stream, _) = listener.accept().unwrap();
            let _ = read_http_request(&mut stream);
            write_http(
                &mut stream,
                "200 OK",
                r#"{"ok":true,"data":[
                    {"id":"discipline-skills@team-a","name":"discipline-skills","version":"1.0.0","description":"Skills","state":"enabled","scope":{"kind":"team","teamId":"team-a"},"source":{"kind":"bundled","address":"discipline-skills","found":true},"contributions":[]},
                    {"id":"discipline-skills@team-b","name":"discipline-skills","version":"1.0.0","description":"Skills","state":"enabled","scope":{"kind":"team","teamId":"team-b"},"source":{"kind":"bundled","address":"discipline-skills","found":true},"contributions":[]}
                ]}"#,
            );
        });

        let s1_http = session("ws-1", "u-ada", port);
        let client =
            Client::with_config(rune_http::ClientConfig::new().proxy(rune_http::ProxyConfig::None));
        initial_job(&client, &s1_http, &|| true);
        rt.update(|state, tx| assert!(state.poll_screen(tx)));
        rt.frame(1. / 60.);

        // Default team-a already has discipline-skills installed -> install button hidden.
        assert_eq!(
            rt.state.navigation.plugins.selected_team.as_deref(),
            Some("team-a")
        );
        assert!(!has_key(&rt, "install-discipline-skills"));

        // Switch to team-b -> install button appears.
        rt.update(|state, _| state.select_plugin_team("team-b".into()));
        rt.frame(1. / 60.);
        assert!(has_key(&rt, "install-discipline-skills"));

        // Trigger install -> definite 422 refusal keeps error + rows visible AND allows retry.
        rt.update(|state, _| state.install_plugin("discipline-skills".into()));
        rt.frame(1. / 60.);
        assert!(!has_key(&rt, "install-discipline-skills"));
        let Command::Screen(_, refuse_job) = jobs.try_recv().unwrap() else {
            panic!()
        };
        refuse_job(&client, &s1_http, &|| true);
        rt.update(|state, tx| assert!(state.poll_screen(tx)));
        rt.frame(1. / 60.);
        assert_eq!(
            rt.state.navigation.plugins.notice,
            Some("Could not install bundled plugin. Refresh and try again.")
        );
        assert_eq!(rt.state.navigation.plugins.rows.len(), 2);
        assert!(jobs.try_recv().is_err());
        assert!(has_key(&rt, "install-discipline-skills"));

        // Retry install -> 500 unknown outcome keeps error, blocks blind re-install, shows Retry.
        rt.update(|state, _| state.install_plugin("discipline-skills".into()));
        let Command::Screen(_, unknown_job) = jobs.try_recv().unwrap() else {
            panic!()
        };
        unknown_job(&client, &s1_http, &|| true);
        rt.update(|state, tx| assert!(state.poll_screen(tx)));
        rt.frame(1. / 60.);
        assert_eq!(rt.state.navigation.plugins.notice, Some(INSTALL_UNKNOWN));
        assert!(has_key(&rt, "plugins-retry"));
        assert!(!has_key(&rt, "install-discipline-skills"));
        rt.update(|state, _| state.install_plugin("discipline-skills".into()));
        assert!(jobs.try_recv().is_err());

        // Refresh checks ground-truth status and re-enables install when still absent on team-b.
        rt.update(|state, _| state.refresh_plugins());
        let Command::Screen(_, refresh_job) = jobs.try_recv().unwrap() else {
            panic!()
        };
        refresh_job(&client, &s1_http, &|| true);
        rt.update(|state, tx| assert!(state.poll_screen(tx)));
        rt.frame(1. / 60.);
        assert!(rt.state.navigation.plugins.notice.is_none());
        assert!(has_key(&rt, "install-discipline-skills"));

        // Final install succeeds and triggers reload.
        rt.update(|state, _| state.install_plugin("discipline-skills".into()));
        let Command::Screen(_, ok_job) = jobs.try_recv().unwrap() else {
            panic!()
        };
        ok_job(&client, &s1_http, &|| true);
        rt.update(|state, tx| assert!(state.poll_screen(tx)));
        let Command::Screen(_, reload_job) = jobs.try_recv().unwrap() else {
            panic!()
        };
        reload_job(&client, &s1_http, &|| true);
        rt.update(|state, tx| assert!(state.poll_screen(tx)));
        rt.frame(1. / 60.);
        assert!(rt.state.navigation.plugins.notice.is_none());
        assert_eq!(rt.state.navigation.plugins.rows.len(), 2);
        assert!(has_key(&rt, "plugin-discipline-skills@team-b"));
        assert!(!has_key(&rt, "install-discipline-skills"));

        server.join().unwrap();
    }

    #[test]
    fn navigation_focus_ime_retry_stale_reply_and_background_polling() {
        let (commands, jobs) = mpsc::channel();
        let s1 = session("ws-1", "u-ada", 1);
        let state = state_with(PathBuf::new(), Ok(s1.clone()), commands, Default::default());
        let mut rt = Runtime::new(state, crate::view, (720., 580.), Env::new(false, 2.));
        rt.frame(1. / 60.);

        // Open Plugins from Home (Recent conversations).
        rt.update(|state, tx| state.open_plugins(tx));
        rt.frame(1. / 60.);
        assert_eq!(focused_key(&rt).as_deref(), Some("plugins-query"));

        // Verify search input and Search button fit inside viewport.
        let elements = rt.elements();
        let rect = |key| {
            elements
                .iter()
                .find(|el| el.key.as_deref() == Some(key))
                .unwrap()
                .rect
        };
        let input_rect = rect("plugins-query");
        let btn_rect = rect("plugins-search");
        assert!(
            input_rect[2] >= 200. && btn_rect[2] >= 40. && btn_rect[0] + btn_rect[2] <= 720.,
            "plugins search row layout broken: input={input_rect:?} btn={btn_rect:?}"
        );

        let Command::Screen(_, initial_job) = jobs.try_recv().unwrap() else {
            panic!()
        };

        // While Plugins is active, main::poll does NOT dispatch background reader queries.
        rt.update(|state, tx| {
            crate::poll(state, 1. / 60., tx);
        });
        assert!(jobs.try_recv().is_err());

        // Typing and pressing Enter submits a new search and discards the old receiver.
        rt.paste("discipline-skills");
        let enter = KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        };
        rt.key(enter.clone());
        rt.key_up(enter);
        rt.frame(1. / 60.);
        assert_eq!(rt.state.navigation.plugins.query.text, "discipline-skills");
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
        assert!(has_key(&rt, "plugins-retry"));
        rt.update(|state, _| state.refresh_plugins());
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
                &open_user_body("u-ada", r#"[{"id":"team-1","name":"Harbor Studio"}]"#),
            );
            let (mut stream, _) = listener.accept().unwrap();
            let req = read_http_request(&mut stream);
            assert_eq!(
                request_body(&req),
                object([("text", "discipline-skills".into())])
            );
            write_http(
                &mut stream,
                "200 OK",
                r#"{"ok":true,"data":[{"id":"discipline-skills","name":"discipline-skills","version":"1.0.0","description":"Skills","state":"available","adds":[]},{"id":"docs@team-1","name":"Docs","version":"1","description":null,"state":"enabled","scope":{"kind":"team","teamId":"team-1"},"contributions":[]}]}"#,
            );
        });
        let s1_http = session("ws-1", "u-ada", port);
        let client =
            Client::with_config(rune_http::ClientConfig::new().proxy(rune_http::ProxyConfig::None));
        retry_job(&client, &s1_http, &|| true);
        server.join().unwrap();
        rt.update(|state, tx| assert!(state.poll_screen(tx)));
        rt.frame(1. / 60.);
        assert!(rt.state.navigation.plugins.notice.is_none());
        assert_eq!(rt.state.navigation.plugins.rows.len(), 2);
        assert!(!has_key(&rt, "plugins-retry"));
        assert!(has_key(&rt, "plugin-discipline-skills"));
        assert!(has_key(&rt, "plugin-docs@team-1"));
        assert!(has_key(&rt, "install-discipline-skills"));

        // Active IME preedit blocks Escape, Search submission, and Install.
        rt.update(|_, tx| tx.focus("plugins-query", false));
        rt.frame(1. / 60.);
        rt.ime(Ime::Preedit("あ".into(), Some((0, 3)), Vec::new()));
        rt.frame(1. / 60.);
        assert!(rt.state.navigation.plugins.query.preedit().is_some());
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(1. / 60.);
        assert_eq!(rt.state.navigation.destination, Destination::Plugins);
        rt.update(|state, _| state.refresh_plugins());
        rt.update(|state, _| state.install_plugin("discipline-skills".into()));
        assert!(jobs.try_recv().is_err());

        // Ending IME preedit lets Escape close Plugins and leave no focus.
        rt.ime(Ime::Commit("あ".into()));
        rt.frame(1. / 60.);
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(1. / 60.);
        assert_eq!(rt.state.navigation.destination, Destination::Home);
        assert!(rt.state.navigation.plugins.pending.is_none());
        assert_eq!(focused_key(&rt), None);
    }

    #[test]
    fn worker_blocks_plugin_actions_after_identity_change_and_resets_screen() {
        const ID: &str = "5da661a5-412b-4ce3-b486-d8ca0bfba719";
        let profile = PathBuf::from(format!("/tmp/hi-plg-{}", std::process::id()));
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
        let install_hits = Arc::new(AtomicUsize::new(0));
        let (u_srv, hits_srv) = (user.clone(), install_hits.clone());
        thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let req = read_http_request(&mut stream);
                if req.starts_with("GET /api/health/auth") {
                    let body =
                        format!(r#"{{"status":"ok","userId":"{}"}}"#, *u_srv.lock().unwrap());
                    write_http(&mut stream, "200 OK", &body);
                } else if req.starts_with("POST /api/actions/open_user") {
                    write_http(
                        &mut stream,
                        "200 OK",
                        &open_user_body("u-ada", r#"[{"id":"team-1","name":"Harbor Studio"}]"#),
                    );
                } else if req.starts_with("POST /api/actions/search_plugins") {
                    write_http(&mut stream, "200 OK", REAL_SEARCH_PLUGINS);
                } else if req.starts_with("POST /api/actions/edit_plugin") {
                    hits_srv.fetch_add(1, Ordering::SeqCst);
                    write_http(&mut stream, "200 OK", r#"{"ok":true,"data":{}}"#);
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
        let pending = navigation::dispatch(&cmd_tx, &s1, Search(String::new())).unwrap();
        let catalog = pending
            .recv_timeout(Duration::from_secs(3))
            .unwrap()
            .unwrap();
        assert_eq!(catalog.plugins.len(), 2);
        wake_rx.recv_timeout(Duration::from_secs(3)).unwrap();

        // After identity changes on the server, Install and Edit are blocked before hitting /api/actions/edit_plugin.
        *user.lock().unwrap() = "u-other".into();
        let pending = navigation::dispatch(
            &cmd_tx,
            &s1,
            Install {
                source: InstallSource::Bundled("discipline-skills".into()),
                team: "team-1".into(),
            },
        )
        .unwrap();
        assert_eq!(
            pending.recv_timeout(Duration::from_secs(3)).unwrap(),
            Err(WORKSPACE_UNAVAILABLE)
        );
        let edit_pending = navigation::dispatch(
            &cmd_tx,
            &s1,
            Edit {
                plugin: Plugin {
                    id: "discipline-skills@team-1".into(),
                    name: "discipline-skills".into(),
                    version: "1.0.0".into(),
                    description: None,
                    state: PluginState::Enabled,
                    team_id: Some("team-1".into()),
                    source: None,
                    contributions: vec![],
                },
                change: Change::Remove,
            },
        )
        .unwrap();
        assert_eq!(
            edit_pending.recv_timeout(Duration::from_secs(3)).unwrap(),
            Err(WORKSPACE_UNAVAILABLE)
        );
        assert_eq!(install_hits.load(Ordering::SeqCst), 0);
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
        let _ = fs::remove_dir_all(&profile);

        // Verify draft preservation and screen reset on identity change.
        let draft_profile =
            std::env::temp_dir().join(format!("hi-plugins-draft-{}", new_key().unwrap()));
        fs::create_dir(&draft_profile).unwrap();
        let s1 = session("ws-1", "u-ada", 1);
        let s2 = session("ws-1", "u-other", 1);
        let scope = s1.scope("thread");
        let saved = Record {
            text: "Unsaved draft".into(),
            key: None,
        };
        scope.save(&draft_profile, &saved).unwrap();

        let (commands, jobs) = mpsc::channel();
        let mut state = state_with(
            draft_profile.clone(),
            Ok(s1.clone()),
            commands,
            crate::reader::Reader::test_thread(),
        );
        state.open_composer("thread");
        state.record(crate::route::Route::conversation("thread"));
        let mut rt = Runtime::new(state, crate::view, (720., 580.), Env::new(false, 2.));
        rt.frame(1. / 60.);

        rt.update(|state, tx| state.open_plugins(tx));
        let _ = jobs.try_recv().unwrap();
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(1. / 60.);
        assert_eq!(rt.state.navigation.destination, Destination::Home);
        assert!(rt.state.reader.is_thread("thread"));
        assert_eq!(rt.state.composer.draft_text(), "Unsaved draft");

        // Post-check identity change on an in-flight install marks uncertain and blocks retry.
        rt.update(|state, tx| state.open_plugins(tx));
        let _ = jobs.try_recv().unwrap();
        rt.state.navigation.plugins.teams = vec![Team {
            id: "team-1".into(),
            name: "Harbor Studio".into(),
        }];
        rt.state.navigation.plugins.selected_team = Some("team-1".into());
        rt.state.navigation.plugins.rows = vec![Plugin {
            id: "discipline-skills".into(),
            name: "discipline-skills".into(),
            version: "1.0.0".into(),
            description: None,
            state: PluginState::Available,
            team_id: None,
            source: None,
            contributions: vec![],
        }];
        rt.update(|state, _| state.install_plugin("discipline-skills".into()));
        let Command::Screen(_, post_check_job) = jobs.try_recv().unwrap() else {
            panic!()
        };
        let calls = AtomicUsize::new(0);
        post_check_job(&Client::new(), &s1, &|| {
            calls.fetch_add(1, Ordering::SeqCst) == 0
        });
        rt.update(|state, tx| assert!(state.poll_screen(tx)));
        assert_eq!(rt.state.navigation.plugins.notice, Some(INSTALL_UNKNOWN));
        assert!(
            rt.state
                .navigation
                .plugins
                .uncertain
                .contains(&("discipline-skills".into(), "team-1".into()))
        );

        // Session identity switch via poll_screen wipes Plugins state.
        rt.state.status = Ok(s2);
        rt.update(|state, tx| assert!(state.poll_screen(tx)));
        assert_eq!(rt.state.navigation.destination, Destination::Home);
        assert!(rt.state.navigation.plugins.rows.is_empty());
        assert!(rt.state.navigation.plugins.uncertain.is_empty());

        // main::poll IDENTITY_CHANGED also suspends Plugins and wipes state.
        let (upd_tx, upd_rx) = mpsc::channel();
        rt.state.status = Ok(s1);
        rt.state.updates = Some(upd_rx);
        rt.update(|state, tx| state.open_plugins(tx));
        rt.paste("doc");
        upd_tx
            .send((Err(IDENTITY_CHANGED), None, false, None))
            .unwrap();
        rt.update(|state, tx| assert!(crate::poll(state, 1. / 60., tx)));
        assert_eq!(rt.state.navigation.destination, Destination::Home);
        assert!(rt.state.navigation.plugins.query.text.is_empty());
        assert!(rt.state.navigation.plugins.pending.is_none());

        let _ = fs::remove_dir_all(draft_profile);
    }
}
