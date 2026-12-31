//! What a plugin's page and a team's box say about a plugin (plugin-page.ts), from
//! `search_plugins`. An installed plugin's parts are real rows; one not installed yet reads its
//! manifest's.

use crate::people::words::{Pair, join_words, since_words};
use crate::reader::list;
use crate::reader::{parse_iso_ms, string};
use crate::sidebar_lists::{Clock, Team, names_of};
use crate::workflows::words::{filled, first_cased};
use hyperidle_domain::js_space;
use hyperidle_domain::sort;
use serde_json::Value;
use std::collections::HashMap;

const DAY: i64 = 86_400_000;

/// "team-habits" is "Team habits".
pub fn plugin_name(name: &str) -> String {
    let mut words = String::with_capacity(name.len());
    let mut joined = false;
    for letter in name.chars() {
        if matches!(letter, '-' | '_') {
            if !joined {
                words.push(' ');
            }
            joined = true;
        } else {
            words.push(letter);
            joined = false;
        }
    }
    first_cased(words.trim_matches(js_space), true)
}

/// "today", "yesterday", "3 days ago", "last week", "2 weeks ago", "on 3 July"; nothing for no
/// time.
pub fn ago_words(at: &str, clock: Clock) -> Option<String> {
    let then = parse_iso_ms(at)?;
    let days = (clock.now_ms - then).max(0) / DAY;
    // Sevenths, rounded as `Math.round` does.
    let weeks = (days * 2 + 7) / 14;
    Some(match (days, weeks) {
        (0, _) => "today".into(),
        (1, _) => "yesterday".into(),
        (..5, _) => format!("{days} days ago"),
        (_, 1) => "last week".into(),
        (_, ..9) => format!("{weeks} weeks ago"),
        _ => format!("on {}", since_words(at, clock)?),
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stand {
    On,
    Off,
    New,
}

impl Stand {
    pub fn of(listing: &Value) -> Self {
        match string(listing, "state") {
            Some("available") => Self::New,
            Some("enabled") => Self::On,
            _ => Self::Off,
        }
    }

    pub fn words(self) -> &'static str {
        match self {
            Self::On => "On",
            Self::Off => "Off",
            Self::New => "Not installed",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Agent {
    /// The agent's user id; none until the plugin is installed.
    pub id: Option<String>,
    pub name: String,
    pub what: Option<String>,
    /// What the plugin gives it, or that it is paused with the plugin.
    pub comes: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    /// What `edit_plugin`'s restore names.
    pub key: String,
    pub what: String,
    pub why: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Page {
    pub name: String,
    pub about: Option<String>,
    pub version: String,
    pub state: Stand,
    pub stand: String,
    pub agents: Vec<Agent>,
    pub skills: Vec<Pair>,
    pub reasons: Vec<Pair>,
    pub services: Vec<Pair>,
    pub from: String,
    pub for_whom: String,
    pub installed: Option<String>,
    pub changed: Vec<Change>,
}

/// One thing a plugin adds, the same for a real row and a manifest line.
struct Part<'a> {
    kind: &'a str,
    slot: Option<&'a str>,
    label: &'a str,
    /// The name of the agent it belongs to.
    agent: Option<&'a str>,
    /// The agent's user id, for an installed agent.
    id: Option<&'a str>,
    what: Option<&'a str>,
}

fn parts<'a>(listing: &'a Value, users: &'a [Value]) -> Vec<Part<'a>> {
    let text = |row: &'a Value, field: &str| string(row, field);
    if Stand::of(listing) == Stand::New {
        return list(listing, "adds")
            .iter()
            .map(|a| Part {
                kind: text(a, "kind").unwrap_or(""),
                slot: text(a, "slot"),
                label: text(a, "label").unwrap_or(""),
                agent: text(a, "agent"),
                id: None,
                what: text(a, "what"),
            })
            .collect();
    }
    let rows = list(listing, "contributions");
    let agents: HashMap<&str, &str> = rows
        .iter()
        .filter(|c| string(c, "kind") == Some("agent"))
        .filter_map(|c| Some((string(c, "entityId")?, string(c, "label")?)))
        .collect();
    let what: HashMap<&str, Option<&str>> = users
        .iter()
        .filter_map(|u| Some((string(u, "id")?, string(u, "what"))))
        .collect();
    rows.iter()
        .map(|c| {
            let kind = text(c, "kind").unwrap_or("");
            let entity = text(c, "entityId").filter(|_| kind == "agent");
            Part {
                kind,
                slot: text(c, "slot"),
                label: text(c, "label").unwrap_or(""),
                agent: filled(c, "agentId").and_then(|id| agents.get(id).copied()),
                id: entity,
                what: entity.and_then(|id| what.get(id).copied().flatten()),
            }
        })
        .collect()
}

fn count(n: usize, one: &str, many: &str) -> Option<String> {
    (n > 0).then(|| format!("{n} {}", if n == 1 { one } else { many }))
}

fn joined(words: [Option<String>; 4]) -> String {
    join_words(&words.into_iter().flatten().collect::<Vec<_>>())
}

/// "1 agent, 2 skills and 2 reasons to start".
fn adds_words(listing: &Value) -> String {
    let field = match Stand::of(listing) {
        Stand::New => "adds",
        _ => "contributions",
    };
    let n = |kind: &str, slot: Option<&str>| {
        list(listing, field)
            .iter()
            .filter(|p| string(p, "kind").unwrap_or("") == kind && string(p, "slot") == slot)
            .count()
    };
    joined([
        count(n("agent", None), "agent", "agents"),
        count(n("document", Some("skill")), "skill", "skills"),
        count(n("workflow", None), "reason to start", "reasons to start"),
        count(n("mcp_server", None), "service", "services"),
    ])
}

/// What one agent gets from the plugin; every skill is for every agent.
fn comes_words(agent: &str, parts: &[Part]) -> String {
    let skills = parts.iter().filter(|p| p.slot == Some("skill")).count();
    let reasons = parts
        .iter()
        .filter(|p| p.kind == "workflow" && p.agent == Some(agent))
        .count();
    let instructions = parts
        .iter()
        .any(|p| p.slot == Some("agent_file") && p.agent == Some(agent));
    joined([
        instructions.then(|| "Instructions".to_owned()),
        count(skills, "skill", "skills"),
        count(reasons, "reason to start", "reasons to start"),
        None,
    ])
}

/// The address without its scheme and its ".git".
fn repository(address: &str) -> &str {
    let scheme = address
        .split_once("://")
        .filter(|(scheme, _)| {
            !scheme.is_empty() && scheme.bytes().all(|b| b.is_ascii_lowercase() || b == b'+')
        })
        .map_or(address, |(_, rest)| rest);
    scheme.strip_suffix(".git").unwrap_or(scheme)
}

fn from_words(listing: &Value) -> String {
    let shipped = || "Comes with HyperIdle".to_owned();
    if Stand::of(listing) == Stand::New {
        return shipped();
    }
    let none = Value::Null;
    let source = listing.get("source").unwrap_or(&none);
    let address = string(source, "address").unwrap_or("");
    let gone = if source.get("found").and_then(Value::as_bool) == Some(true) {
        ""
    } else {
        ", no longer there"
    };
    match string(source, "kind") {
        Some("bundled") => shipped(),
        Some("git") => format!("From {}", repository(address)),
        Some("zip") => {
            let file = address.rsplit(['\\', '/']).next().unwrap_or(address);
            format!("From the zip file {file}{gone}")
        }
        _ => format!("From the folder {address}{gone}"),
    }
}

/// What someone changed, and how to say "it" for that kind.
fn changed_what(part: &Value, agent: Option<&str>) -> (String, &'static str) {
    let label = string(part, "label").unwrap_or("");
    match (string(part, "slot"), string(part, "kind")) {
        (Some("agent_file"), _) => (format!("{}'s instructions", agent.unwrap_or(label)), "them"),
        (Some("skill"), _) => (label.to_owned(), "this skill"),
        (Some("prompt"), _) => (format!("{label}, what it asks"), "it"),
        (_, Some("workflow")) => (format!("{label}, when it starts"), "it"),
        _ => (format!("{label}, the agent"), "it"),
    }
}

/// `team` is the one the page was opened from: a team plugin not installed would go there.
pub fn page(
    listing: &Value,
    users: &[Value],
    you: &str,
    team: Option<&Team>,
    clock: Clock,
) -> Page {
    let parts = parts(listing, users);
    let state = Stand::of(listing);
    let adds = adds_words(listing);
    let team_name = |id: Option<&str>| {
        let id = id.unwrap_or("");
        team.filter(|t| t.id == id)
            .map(|t| t.name.as_str())
            .or_else(|| {
                users
                    .iter()
                    .flat_map(|u| list(u, "teams"))
                    .find(|t| string(t, "id") == Some(id))
                    .and_then(|t| string(t, "name"))
            })
            .unwrap_or("")
    };
    let for_team = if state == Stand::New {
        team.map(|t| t.name.as_str())
    } else {
        Some(team_name(
            listing.get("scope").and_then(|s| string(s, "teamId")),
        ))
    }
    .filter(|name| !name.is_empty());
    let first_names = names_of(users.iter().filter_map(|u| {
        let run = u.get("run").and_then(Value::as_bool) == Some(true);
        Some((string(u, "id")?, string(u, "name")?, run))
    }));
    let name_of = |id: Option<&str>| match id {
        Some(id) if id == you => Some("you".to_owned()),
        Some(id) if !id.is_empty() => first_names.get(id).cloned(),
        _ => None,
    };
    let agent_names: HashMap<&str, &str> = parts
        .iter()
        .filter_map(|p| Some((p.id?, p.label)))
        .collect();
    let of_kind = |kind: &'static str| parts.iter().filter(move |p| p.kind == kind);
    let pair = |what: &str, why: String| Pair::new(what, why);

    let installed = (state != Stand::New).then(|| {
        let at = since_words(string(listing, "installedAt").unwrap_or(""), clock)
            .map_or_else(String::new, |at| format!(" {at}"));
        match filled(listing, "installedBy") {
            Some(by) => format!(
                "Installed{at} by {}",
                name_of(Some(by)).unwrap_or_else(|| "someone".into())
            ),
            None => format!("Installed{at}"),
        }
    });
    let mut detached: Vec<&Value> = if state == Stand::New {
        Vec::new()
    } else {
        list(listing, "contributions")
            .iter()
            .filter(|c| string(c, "detachedAt").is_some())
            .collect()
    };
    detached.sort_by(|a, b| {
        sort::names(
            string(a, "detachedAt").unwrap_or(""),
            string(b, "detachedAt").unwrap_or(""),
        )
    });
    let changed = detached
        .into_iter()
        .map(|c| {
            let agent = filled(c, "agentId").and_then(|id| agent_names.get(id).copied());
            let (what, it) = changed_what(c, agent);
            let by = match name_of(string(c, "detachedBy")) {
                Some(who) if who == "you" => "You".into(),
                Some(who) => who,
                None => "Someone".to_owned(),
            };
            let ago = ago_words(string(c, "detachedAt").unwrap_or(""), clock)
                .map_or_else(String::new, |ago| format!(" {ago}"));
            Change {
                key: string(c, "key").unwrap_or("").into(),
                what,
                why: format!("{by} edited {it}{ago}"),
            }
        })
        .collect();

    Page {
        name: plugin_name(string(listing, "name").unwrap_or("")),
        about: string(listing, "description").map(str::to_owned),
        version: string(listing, "version").unwrap_or("").into(),
        state,
        stand: match state {
            Stand::On => format!("On. It added {adds}."),
            Stand::Off => "Off. What it added is paused, not gone.".into(),
            Stand::New => format!("Not installed. Installing adds {adds}."),
        },
        agents: of_kind("agent")
            .map(|a| Agent {
                id: a.id.map(str::to_owned),
                name: a.label.into(),
                what: a.what.map(str::to_owned),
                comes: if state == Stand::Off {
                    "Paused with the plugin".into()
                } else {
                    comes_words(a.label, &parts)
                },
            })
            .collect(),
        skills: parts
            .iter()
            .filter(|p| p.slot == Some("skill"))
            .map(|s| {
                let why = for_team.map_or_else(String::new, |t| format!("For every agent in {t}"));
                pair(s.label, why)
            })
            .collect(),
        reasons: of_kind("workflow")
            .map(|r| {
                let why = r
                    .agent
                    .filter(|a| !a.is_empty())
                    .map_or_else(String::new, |a| format!("Starts {a}"));
                pair(r.label, why)
            })
            .collect(),
        services: of_kind("mcp_server")
            .map(|s| pair(s.label, "An MCP server that comes with the plugin".into()))
            .collect(),
        from: from_words(listing),
        for_whom: for_team.map_or_else(String::new, |t| format!("For the {t} team")),
        installed,
        changed,
    }
}

/// What a plugin says in a team's box: how it stands, then what it adds.
pub fn line(listing: &Value) -> String {
    match Stand::of(listing) {
        Stand::New => "Comes with HyperIdle · not installed".into(),
        Stand::Off => "Off · what it added is paused".into(),
        Stand::On => {
            let adds = adds_words(listing);
            if adds.is_empty() {
                "On".into()
            } else {
                format!("On · {adds}")
            }
        }
    }
}

/// Whether a team's box lists the plugin: every one not installed, and the team's own.
pub fn for_team(listing: &Value, team: &str) -> bool {
    Stand::of(listing) == Stand::New
        || listing.get("scope").and_then(|s| string(s, "teamId")) == Some(team)
}
