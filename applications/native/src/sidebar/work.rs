//! The list below the separator while Work is shown, narrowed to one team or not.

use super::{Sidebar, Spine, Ways, mode, section};
use crate::{
    State,
    design::{nav, surfaces},
    reader::object,
    route::Page,
    sidebar_lists::count_tasks,
};
use rune::{El, Tx};

const EMPTY: &str =
    "No tasks here yet. Hand something to an agent in a conversation and it shows up here.";

const ALL: &str = "All teams";

pub(super) fn list(sidebar: &Sidebar, page: &Page) -> Vec<El> {
    let other = sidebar.views.work;
    let switch = mode(Spine::Work, "Work view", "My order", other);
    let mut out = vec![nav::nav_bar([picker(sidebar, page), switch])];
    let ways = Ways {
        archive: Some(archive),
        place: Some("edit_task"),
        head: None,
    };
    out.extend(section(sidebar, Spine::Work, other, EMPTY, ways));
    out
}

/// The team Work is narrowed to, the way to its page, and the menu of teams while open.
fn picker(sidebar: &Sidebar, page: &Page) -> El {
    let teams = &sidebar.cache.teams;
    let chosen = sidebar.team.as_deref();
    let team = teams.iter().find(|(team, _)| Some(&*team.id) == chosen);
    let name = team.map_or(ALL, |(team, _)| &team.name);
    let button =
        nav::team_btn("team", name, sidebar.team_menu).on_press(|s: &mut State| s.toggle_teams());
    let link = team.map(|(team, _)| {
        let current = matches!(page, Page::Team { name } if *name == team.name);
        let name = team.name.clone();
        nav::team_link("team-link", current).on_press(move |s: &mut State, tx: &mut Tx| {
            s.go(Page::Team { name: name.clone() }.into(), tx);
        })
    });
    let menu = sidebar.team_menu.then(|| {
        let all = (None, ALL, sidebar.cache.open_tasks);
        let each = teams
            .iter()
            .map(|(team, open)| (Some(&*team.id), &*team.name, *open));
        let rows = std::iter::once(all).chain(each).map(|(id, name, open)| {
            let key = id.map_or("team-all".into(), |id| format!("team-{id}"));
            let id = id.map(str::to_owned);
            surfaces::menu_row(key, chosen == id.as_deref(), name, &count_tasks(open))
                .on_press(move |s: &mut State| s.pick_team(id.clone()))
        });
        surfaces::menu("Work of one team", None, rows)
    });
    nav::team_pick(button, link, menu)
}

/// Archives a finished task and reads the tasks again.
fn archive(s: &mut State, id: &str) {
    let body = object([("id", id.into()), ("archived", true.into())]);
    s.sidebar_write(vec![("edit_task", body)], |s, _| s.reread("tasks"));
}
