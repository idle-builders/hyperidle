//! Plugins.tsx `PluginScreen`: a plugin's page, and every change the old app asks the server
//! for. What it says is worked out in `words` when something is read or the minute turns.

pub(crate) mod words;
mod writes;

use writes::team_route;
pub(crate) use writes::{Press, Writing, edit};

use crate::design::{controls, controls::Kind, controls::Size, marks, page, surfaces, theme};
use crate::load::Load;
use crate::people::page::{list, opening, rows, start};
use crate::route::{Removed, Route};
use crate::sidebar_lists::{Team, teams_of};
use crate::{
    State,
    navigation::Destination,
    reader::{object, string},
};
use rune::{El, Tx, text};
use serde_json::Value;
use std::{rc::Rc, time::Duration};

/// useNow: how often ages are worked out again.
const TICK: i64 = 30_000;

#[derive(Default)]
pub struct Panel {
    open: Option<Open>,
}

struct Open {
    id: String,
    /// What `?team=` names: the team it was opened from, empty without one.
    from: String,
    me: Load,
    users: Load,
    plugins: Load,
    model: Option<((u64, i64), Rc<Model>)>,
    /// New whenever something shown changed.
    rev: u64,
    tried: bool,
    problem: Option<String>,
    visit: u64,
}

struct Model {
    page: words::Page,
    /// The team it is opened from, else your first; a team plugin would be installed there.
    team: Option<Team>,
    /// What the way back says and leads to.
    back: String,
}

impl Panel {
    pub(crate) fn changed(&mut self, topic: &str) {
        if let Some(open) = &mut self.open {
            open.users.changed(topic);
        }
    }

    pub(crate) fn reread(&mut self) {
        if let Some(open) = &mut self.open {
            for load in [&mut open.me, &mut open.users, &mut open.plugins] {
                load.reload();
            }
        }
    }
}

impl State {
    /// Opens `/plugins/<id>?team=`. The same plugin keeps what was read.
    pub(crate) fn open_plugin(&mut self, id: String, from: Option<String>, tx: &mut Tx) {
        let Ok(session) = self.status.clone() else {
            return;
        };
        let from = from.unwrap_or_default();
        if self.navigation.destination == Destination::Plugin
            && let Some(open) = &mut self.navigation.plugins.open
            && open.id == id
        {
            if open.from != from {
                open.from = from;
                open.rev = crate::work::next_rev();
            }
            return;
        }
        if !self.open_destination(Destination::Plugin, None, tx) {
            return;
        }
        tx.scroll_to_instant(page::SCROLL, 0., 0.);
        let read =
            |action, topics: &[&str]| start(&self.wake, &session, action, object([]), topics);
        self.navigation.plugins.open = Some(Open {
            id,
            from,
            me: read("open_user", &[]),
            users: read("search_users", &["users"]),
            plugins: read("search_plugins", &[]),
            model: None,
            rev: crate::work::next_rev(),
            tried: false,
            problem: None,
            visit: crate::work::next_rev(),
        });
    }

    pub(crate) fn poll_plugin(&mut self, tx: &mut Tx) -> bool {
        let Ok(session) = &self.status else {
            return false;
        };
        let clock = self.clock();
        let Some(open) = &mut self.navigation.plugins.open else {
            return false;
        };
        let mut changed = false;
        for load in [&mut open.me, &mut open.users, &mut open.plugins] {
            load.reconnect(&session.link);
            changed |= load.poll();
        }
        if changed {
            open.rev = crate::work::next_rev();
            // The old failure line is made anew, so a later one has not been tried.
            if open.plugins.problem().is_none() && listing(open).is_some() {
                open.tried = false;
            }
        }
        let stamp = (open.rev, clock.now_ms.div_euclid(TICK));
        let stale = open.model.as_ref().is_none_or(|(had, _)| *had != stamp);
        if stale {
            open.model = model(open, clock).map(|model| (stamp, Rc::new(model)));
        }
        if open.model.is_some() {
            tx.wake_after(Duration::from_millis(TICK as u64));
        }
        changed || (stale && open.model.is_some())
    }
}

pub(crate) fn teams(users: &[Value]) -> Vec<Team> {
    let memberships = users
        .iter()
        .flat_map(|u| list(u, "teams"))
        .filter_map(|t| Some((string(t, "id")?, string(t, "name")?)));
    teams_of(memberships)
}

fn model(open: &Open, clock: crate::sidebar_lists::Clock) -> Option<Model> {
    let users = open.users.data()?;
    let listing = listing(open)?;
    let users = users.as_array().map(Vec::as_slice).unwrap_or_default();
    let me = open.me.data().and_then(|d| d.get("user"));
    let you = me.and_then(|u| string(u, "id")).unwrap_or_default();
    let first = || {
        let team = list(me?, "teams").first()?;
        Some(Team {
            id: string(team, "id")?.into(),
            name: string(team, "name")?.into(),
        })
    };
    let team = teams(users)
        .into_iter()
        .find(|t| t.name == open.from)
        .or_else(first);
    Some(Model {
        page: words::page(listing, users, you, team.as_ref(), clock),
        back: team
            .as_ref()
            .map_or_else(|| open.from.clone(), |t| t.name.clone()),
        team,
    })
}

fn listing(open: &Open) -> Option<&Value> {
    rows(Some(&open.plugins))
        .iter()
        .find(|p| string(p, "id") == Some(&open.id))
}

/// A part of the page that is only rows of names and why, and none when there are none.
fn items(title: &str, items: &[crate::people::words::Pair]) -> Option<[El; 2]> {
    (!items.is_empty()).then(|| {
        [
            page::section_head(title, &items.len().to_string()),
            page::adds(items.iter().map(|x| page::who_plain(&x.what, &x.why))),
        ]
    })
}

fn main_column(m: &Rc<Model>) -> El {
    let t = theme();
    let p = &m.page;
    let back = m.back.clone();
    let crumb = page::crumb("crumb-team", &m.back).on_press(opening(team_route(&back)));
    let joins = if p.agents.is_empty() {
        ""
    } else {
        "Its agents join the team it is added for. "
    };
    let said = format!("{joins}Everything it adds is ordinary, and yours to change.");
    let here = p.state != words::Stand::New;
    let agents = p.agents.iter().enumerate().map(|(i, a)| {
        let initials = marks::initials(&a.name);
        let avatar = marks::avatar(marks::Face::Other, &initials, marks::AvatarSize::Message);
        let what = a.what.as_deref().filter(|w| !w.is_empty());
        let heard = [&initials, &a.name, what.unwrap_or(""), &a.comes]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        let to = a.id.clone().filter(|id| here && !id.is_empty());
        let row = page::who(
            format!("plugin-agent-{i}"),
            avatar,
            &a.name,
            what,
            &a.comes,
            false,
            to.is_none(),
        )
        .label(heard);
        match to {
            Some(id) => row.on_press(opening(Route::person(id))),
            None => row,
        }
    });
    let none = p
        .agents
        .is_empty()
        .then(|| page::none("It adds no agents."));
    let mut main = vec![
        page::crumbs("Where you are", [crumb], &p.name),
        page::page_title(&p.name),
        page::stand(None, &p.stand),
        text(said)
            .font(t.t_lead)
            .color(t.ink)
            .wrap()
            .max_w(page::MEASURE),
        page::section_head("Agents", &p.agents.len().to_string()),
        page::adds(none.into_iter().chain(agents)),
    ];
    for (title, rows) in [
        ("Skills", &p.skills),
        ("Reasons to start", &p.reasons),
        ("Services", &p.services),
    ] {
        main.extend(items(title, rows).into_iter().flatten());
    }
    page::column(main)
}

fn button(key: &str, label: &str, kind: Kind) -> El {
    controls::btn(kind, Size::Small, key, label)
}

fn acts(id: &str, m: &Model) -> El {
    let id = id.to_owned();
    if m.page.state == words::Stand::New {
        let team = m.team.clone();
        return page::tbox_acts([button("plugin-install", "Install", Kind::Accent).on_press(
            move |s: &mut State| {
                let Some(team) = &team else {
                    return;
                };
                let scope = object([("kind", "team".into()), ("teamId", team.id.as_str().into())]);
                let source = object([
                    ("kind", "bundled".into()),
                    ("name", id.as_str().into()),
                    ("scope", scope),
                ]);
                let press = Press::Install {
                    team: team.name.clone(),
                };
                s.change_plugin(press, object([("source", source)]));
            },
        )]);
    }
    let on = m.page.state == words::Stand::On;
    let (said, state) = if on {
        ("Switch off", "disabled")
    } else {
        ("Switch on", "enabled")
    };
    let switched = id.clone();
    let switch = button("plugin-switch", said, Kind::Plain).on_press(move |s: &mut State| {
        let input = object([("id", switched.as_str().into()), ("state", state.into())]);
        s.change_plugin(Press::Change, input);
    });
    let removed = Removed {
        id,
        name: m.page.name.clone(),
    };
    let team = m.back.clone();
    let remove = button("plugin-remove", "Remove", Kind::Plain).on_press(move |s: &mut State| {
        let input = object([("id", removed.id.as_str().into()), ("remove", true.into())]);
        let press = Press::Remove {
            team: team.clone(),
            removed: removed.clone(),
        };
        s.change_plugin(press, input);
    });
    page::tbox_acts([switch, remove])
}

/// What the team changed since, each with the way back to the plugin's version.
fn changed_section(id: &str, changed: &[words::Change]) -> Option<El> {
    if changed.is_empty() {
        return None;
    }
    let entries = changed.iter().map(|c| {
        let said = "Put the plugin's version back";
        let (id, key) = (id.to_owned(), c.key.clone());
        let restore = controls::link(format!("plugin-restore-{key}"), said)
            .label(format!("{said}: {}", c.what))
            .on_press(move |s: &mut State| {
                let restore = object([("contribution", key.as_str().into())]);
                let input = object([("id", id.as_str().into()), ("restore", restore)]);
                s.change_plugin(Press::Change, input);
            });
        page::pair(&c.what, Some(&c.why), true)
            .key(format!("change-{}", c.key))
            .child(restore)
    });
    Some(page::tbox_sec(
        [page::tbox_title(
            "Changed by the team",
            &changed.len().to_string(),
        )]
        .into_iter()
        .chain(entries)
        .chain([page::none(
            "A newer version of the plugin leaves these alone.",
        )]),
    ))
}

fn info_box(id: &str, m: &Model, problem: Option<&str>) -> El {
    let p = &m.page;
    let version = format!("Plugin · version {}", p.version);
    let facts = [
        page::fact(&version),
        page::fact_path(&p.from),
        page::fact(&p.for_whom),
    ]
    .into_iter()
    .chain(p.installed.as_deref().map(page::fact));
    let mut parts = vec![page::tbox_head(&p.name, p.state.words()), acts(id, m)];
    parts.extend(
        problem
            .filter(|p| !p.is_empty())
            .map(|said| page::none(said).key("plugin-problem")),
    );
    parts.push(page::tbox_facts(facts).key("facts"));
    parts.extend(changed_section(id, &p.changed).map(|section| section.key("plugin-changes")));
    if p.state != words::Stand::New {
        let said = "Switching it off pauses its agents and reasons to start. Removing it takes its \
                    agents out of the team and archives its documents.";
        parts.push(page::tbox_sec([
            page::tbox_title("Off, or removed", ""),
            page::none(said),
        ]));
    }
    page::tbox(&format!("The plugin {}", p.name), parts)
}

pub fn view(state: &State, base: El) -> El {
    let Some(open) = &state.navigation.plugins.open else {
        return base;
    };
    let chip = marks::chip(marks::Chip::Quiet, "Plugin").self_center();
    if open.plugins.problem().is_some()
        || (open.plugins.data().is_some() && listing(open).is_none())
    {
        let why = match open.plugins.reason() {
            Some(why) => why.to_owned(),
            None => format!("There is no plugin {} here.", open.id),
        };
        let failed = surfaces::failed(
            "failed",
            "This plugin",
            &why,
            open.tried,
            |s: &mut State, _| {
                if let Some(open) = &mut s.navigation.plugins.open {
                    open.tried = true;
                    open.plugins.reload();
                }
            },
        );
        return base.child(page::detail(Some(page::detail_head([chip])), [failed]));
    }
    let Some((stamp, model)) = &open.model else {
        return base.child(page::detail(None, []));
    };
    let about = model.page.about.as_deref().filter(|a| !a.is_empty());
    let head = page::detail_head(std::iter::once(chip).chain(about.map(page::doc_state)));
    // The accent stands for light or dark.
    let version = (theme().accent.r.to_bits(), stamp, &open.problem);
    let body = rune::memo("tk-page", version, || {
        page::page(
            main_column(model),
            info_box(&open.id, model, open.problem.as_deref()),
        )
    });
    base.child(page::detail(Some(head), [body]))
}

#[cfg(test)]
#[path = "plugins/page_tests.rs"]
mod tests;
