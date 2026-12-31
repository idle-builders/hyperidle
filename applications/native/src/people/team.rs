//! People.tsx `TeamScreen`: a team's people and agents, and the box beside them. What it lists is
//! worked out when something is read or the minute turns, not for every frame.

use super::page::{list, opening, rows, start};
use super::words::{self, Doing};
use crate::design::{controls, controls::Kind, controls::Size, marks, page, surfaces, theme};
use crate::load::{Answer, Call, Load, NO_REASON};
use crate::plugins::{
    Press,
    words::{for_team, line, plugin_name},
};
use crate::route::{Page, Removed, Route};
use crate::sidebar_lists::{Clock, latest};
use crate::workflows::{List, team_list};
use crate::{
    State,
    app::Session,
    navigation::{self, Destination, Pending},
    reader::{object, string},
};
use rune::{El, Tx, col, row, text};
use serde_json::Value;
use std::{collections::HashMap, rc::Rc, time::Duration};

/// useNow: how often ages are worked out again.
const TICK: i64 = 30_000;
const FAILED: &str = "That did not work.";

#[derive(Default)]
pub struct Panel {
    open: Option<Open>,
}

struct Open {
    name: String,
    me: Load,
    users: Load,
    /// The page's team among the users' teams, looked up when the users are read.
    team: Option<Value>,
    plugins: Load,
    tasks: Load,
    sessions: Load,
    /// The conversations of each person shown, which say what waits for them.
    threads: HashMap<String, Load>,
    model: Option<((u64, i64), Rc<Model>)>,
    /// New whenever something shown changed.
    rev: u64,
    tried: bool,
    /// The dialog that reopens when the page is back: whether it was the plugin one.
    reopen: Option<bool>,
    problem: Option<String>,
    saves: Vec<Pending<Answer>>,
    /// The workflows, while the team is known.
    list: Option<List>,
}

impl Open {
    fn unavailable(&self, model: &Model) -> bool {
        self.users.problem().is_some() || (self.users.data().is_some() && model.team.is_none())
    }

    fn other_loads(&mut self) -> impl Iterator<Item = &mut Load> {
        [
            &mut self.me,
            &mut self.plugins,
            &mut self.tasks,
            &mut self.sessions,
        ]
        .into_iter()
        .chain(self.threads.values_mut())
    }
}

impl Panel {
    /// What the old page's reads listen to; each read reloads only on its own.
    pub(crate) fn topics(&self) -> Vec<String> {
        ["users", "tasks", "sessions:running", "conversations"]
            .map(str::to_owned)
            .to_vec()
    }

    /// What the Add someone dialog goes by: the team's name, whether you are in it, and
    /// everyone listed.
    pub(super) fn adding(&self) -> Option<(&str, bool, &[Value])> {
        let open = self.open.as_ref()?;
        let (_, model) = open.model.as_ref()?;
        Some((&model.name, model.yours, rows(Some(&open.users))))
    }

    pub(crate) fn list_mut(&mut self) -> Option<&mut List> {
        self.open.as_mut()?.list.as_mut()
    }

    pub(crate) fn changed(&mut self, topic: &str) {
        if let Some(open) = &mut self.open {
            open.users.changed(topic);
            for load in open.other_loads() {
                load.changed(topic);
            }
        }
    }

    /// Reads the plugins and people again, after the Undo of a removal.
    pub(crate) fn reload_plugins(&mut self) {
        if let Some(open) = &mut self.open {
            open.plugins.reload();
            open.users.reload();
        }
    }

    pub(crate) fn reread(&mut self) {
        if let Some(open) = &mut self.open {
            open.users.reload();
            for load in open.other_loads() {
                load.reload();
            }
        }
    }
}

/// Someone on the page: who, what they do, and what they are doing now.
struct Member {
    id: String,
    name: String,
    what: String,
    human: bool,
    initials: String,
    stand: String,
}

/// What the page says, worked out from what was read.
struct Model {
    name: String,
    /// None until the users are read.
    team: Option<String>,
    counts: String,
    /// Each person with their agents; the person is named as their group is said aloud.
    crews: Vec<(String, Member, Vec<Member>)>,
    whole_team: Vec<Member>,
    no_agents: bool,
    /// Who runs the team's agents, when the old page says it.
    runner: Option<(Option<String>, String)>,
    /// You are in this team.
    yours: bool,
    /// Each plugin's id, name and line.
    plugins: Vec<(String, String, String)>,
}

/// The team of that name, from the users' teams (sidebar-lists.ts `teamsOf`).
fn team_named<'a>(users: &'a [Value], name: &str) -> Option<&'a Value> {
    let memberships = users
        .iter()
        .flat_map(|u| list(u, "teams"))
        .filter_map(|t| Some((string(t, "id")?, t)));
    // Equal names keep insertion order in teamsOf's stable sort.
    latest(memberships)
        .into_iter()
        .map(|(_, t)| t)
        .find(|t| string(t, "name") == Some(name))
}

fn model(open: &Open, clock: Clock) -> Model {
    let me = open.me.data().and_then(|d| d.get("user"));
    let you = me.and_then(|u| string(u, "id")).unwrap_or_default();
    let users = rows(Some(&open.users));
    let team = open.team.as_ref();
    let team = team.and_then(|t| Some((string(t, "id")?, t)));
    let id = team.map_or("", |t| t.0);
    let crew = words::crew_of(users, id, you);
    let tasks = rows(Some(&open.tasks));
    let running = words::running_of(rows(Some(&open.sessions)), tasks);
    let mut asking: HashMap<&str, usize> = HashMap::new();
    for t in tasks {
        if matches!(string(t, "need"), Some("input" | "stuck"))
            && let Some(owner) = string(t, "ownerAgentId")
        {
            *asking.entry(owner).or_default() += 1;
        }
    }
    let member = |u: &Value, stand: String| {
        let name = string(u, "name").unwrap_or_default();
        Member {
            id: string(u, "id").unwrap_or_default().into(),
            name: name.into(),
            what: string(u, "what").unwrap_or_default().into(),
            human: string(u, "kind") == Some("human"),
            initials: marks::initials(name),
            stand,
        }
    };
    let agent = |u: &&Value| {
        let id = string(u, "id").unwrap_or_default();
        let doing = Doing {
            paused: string(u, "status") == Some("inactive"),
            unwritten: false,
            running: running.get(id).copied(),
            asking: asking.get(id).copied().unwrap_or(0),
            next_run: None,
        };
        member(u, words::agent_stand(&doing, clock.now_ms))
    };
    let crews: Vec<_> = crew
        .crews
        .iter()
        .map(|(person, agents)| {
            let id = string(person, "id").unwrap_or_default();
            let threads = rows(open.threads.get(id));
            let waiting = words::waiting(threads).map(|(_, need)| need);
            let row = member(person, words::person_stand(waiting, id == you));
            let who = if id == you { "You" } else { &row.name };
            let said = format!("{who} and their agents");
            (said, row, agents.iter().map(agent).collect())
        })
        .collect();
    let yours = me.is_some_and(|u| {
        let mut teams = list(u, "teams").iter();
        teams.any(|t| string(t, "id") == team.map(|t| t.0))
    });
    let runner = team.and_then(|(_, t)| {
        let id = string(t, "defaultRunnerId");
        let name = words::default_runner_name(id, users).filter(|name| !name.is_empty())?;
        Some((id.map(str::to_owned), name.to_owned()))
    });
    let plugins = rows(Some(&open.plugins))
        .iter()
        .filter(|p| for_team(p, id))
        .filter_map(|p| {
            let name = plugin_name(string(p, "name")?);
            Some((string(p, "id")?.to_owned(), name, line(p)))
        })
        .collect();
    Model {
        name: open.name.clone(),
        team: team.map(|t| t.0.to_owned()),
        counts: words::count_words(crews.len(), crew.agents()),
        no_agents: crew.agents() == 0,
        whole_team: crew.whole_team.iter().map(agent).collect(),
        crews,
        runner,
        yours,
        plugins,
    }
}

impl State {
    /// Opens `/teams/<name>`. The same page keeps what was read.
    pub(crate) fn open_team(&mut self, name: String, tx: &mut Tx) {
        let Ok(session) = self.status.clone() else {
            return;
        };
        if self.navigation.destination == Destination::Team
            && self
                .navigation
                .team
                .open
                .as_ref()
                .is_some_and(|o| o.name == name)
        {
            return;
        }
        if !self.open_destination(Destination::Team, tx) {
            return;
        }
        tx.scroll_to_instant(page::SCROLL, 0., 0.);
        let read =
            |action, input, topics: &[&str]| start(&self.wake, &session, action, input, topics);
        self.navigation.team.open = Some(Open {
            name,
            me: read("open_user", object([]), &[]),
            users: read("search_users", object([]), &["users"]),
            team: None,
            plugins: read("search_plugins", object([]), &[]),
            tasks: read("search_tasks", object([]), &["tasks"]),
            sessions: read(
                "search_sessions",
                object([("state", "running".into())]),
                &["sessions:running"],
            ),
            threads: HashMap::new(),
            model: None,
            rev: crate::work::next_rev(),
            tried: false,
            reopen: None,
            problem: None,
            saves: Vec::new(),
            list: None,
        });
    }

    /// Asks once for what waits for each person shown.
    fn read_threads(open: &mut Open, session: &Session, wake: &Option<rune::Waker>) {
        let Some((_, model)) = &open.model else {
            return;
        };
        if open.users.problem().is_some() || model.team.is_none() {
            open.threads.clear();
            return;
        }
        open.tried = false;
        let mut had = std::mem::take(&mut open.threads);
        for (_, person, _) in &model.crews {
            let load = had.remove(&person.id).unwrap_or_else(|| {
                let input = object([("member", person.id.as_str().into())]);
                start(wake, session, "search_threads", input, &["conversations"])
            });
            open.threads.insert(person.id.clone(), load);
        }
    }

    pub(crate) fn poll_team(&mut self, tx: &mut Tx) -> bool {
        let Ok(session) = &self.status else {
            return false;
        };
        let clock = self.clock();
        let Some(open) = &mut self.navigation.team.open else {
            return false;
        };
        open.users.reconnect(&session.link);
        let users_changed = open.users.poll();
        if users_changed {
            open.team = team_named(rows(Some(&open.users)), &open.name).cloned();
        }
        let mut changed = users_changed;
        for load in open.other_loads() {
            load.reconnect(&session.link);
            changed |= load.poll();
        }
        open.saves.retain(|save| {
            let Some(answer) = save.try_answer(navigation::UNSENT) else {
                return true;
            };
            changed = true;
            match answer {
                Err(unsent) => open.problem = Some(unsent.into()),
                // The server did not answer: the old page stays as it is.
                Ok(None) => {}
                Ok(Some(Err(why))) => open.problem = Some(why.unwrap_or_else(|| FAILED.into())),
                Ok(Some(Ok(_))) => {
                    open.problem = None;
                    open.users.reload();
                }
            }
            false
        });
        // The list is there as long as the team is.
        let team = open
            .team
            .as_ref()
            .filter(|_| open.users.problem().is_none());
        match team.and_then(|t| string(t, "id")).map(str::to_owned) {
            Some(team) => {
                let list = open
                    .list
                    .get_or_insert_with(|| List::new(&self.wake, session, &team));
                changed |= list.poll(&team, session);
            }
            None => open.list = None,
        }
        if changed {
            open.rev = crate::work::next_rev();
        }
        let stamp = (open.rev, clock.now_ms.div_euclid(TICK));
        let stale = open.model.as_ref().is_none_or(|(had, _)| *had != stamp);
        if stale {
            let model = Rc::new(model(open, clock));
            let unavailable = open.unavailable(&model);
            open.model = Some((stamp, model));
            if users_changed {
                Self::read_threads(open, session, &self.wake);
                // TeamScreen keeps what was asked to open, but unmounts the form on failure.
                if unavailable {
                    if let Some(dialog) = self.navigation.dialog.take() {
                        open.reopen = Some(dialog.is_plugin());
                    }
                } else {
                    match open.reopen.take() {
                        Some(true) => {
                            let name = open.name.clone();
                            self.add_plugin(name);
                        }
                        Some(false) => self.add_someone(),
                        None => {}
                    }
                }
            }
        }
        tx.wake_after(Duration::from_millis(TICK as u64));
        changed || stale
    }

    /// Changes who runs the team's agents.
    fn set_runner(&mut self, team: &str, person: &str) {
        if !self.navigation.same_session(&self.status) {
            return self.suspend_screens();
        }
        let Some(open) = &mut self.navigation.team.open else {
            return;
        };
        // The system menu can outlive the page that opened it.
        if open.users.problem().is_some()
            || !open
                .model
                .as_ref()
                .is_some_and(|(_, m)| m.yours && m.team.as_deref() == Some(team))
        {
            return;
        }
        let input = object([("id", person.into()), ("defaultRunnerFor", team.into())]);
        let sent = self
            .status
            .as_ref()
            .ok()
            .zip(self.commands.as_ref())
            .and_then(|(session, commands)| {
                navigation::dispatch(commands, session, Call("edit_user", input))
            });
        match sent {
            Some(pending) => open.saves.push(pending),
            None => open.problem = Some(navigation::UNSENT.into()),
        }
    }
}

fn who(m: &Member, large: bool) -> El {
    let face = if m.human {
        marks::Face::Person
    } else {
        marks::Face::Other
    };
    let avatar = marks::avatar(face, &m.initials, marks::AvatarSize::Message);
    let what = (!m.what.is_empty()).then_some(m.what.as_str());
    let said = [&m.initials, &m.name, &m.what, &m.stand]
        .into_iter()
        .filter(|part| !part.is_empty())
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(" ");
    let key = format!("who-{}", m.id);
    page::who(key, avatar, &m.name, what, &m.stand, large, false)
        .label(said)
        .on_press(opening(Route::person(m.id.clone())))
}

/// app.css `.crew-agents`.
fn agents(members: &[Member]) -> El {
    let t = theme();
    col()
        .ml(t.sp_4)
        .pl(t.sp_4)
        .border_sides([0., 0., 0., t.line_w], t.line_strong)
        .border_layout()
        .children(members.iter().map(|m| who(m, false)))
}

fn main_column(m: &Rc<Model>, workflows: Option<El>) -> El {
    let t = theme();
    let said = "A team can be a product team, a function such as sales, or a group across \
                functions. Its conversations and knowledge are open to everyone; its work is what \
                Work shows when you pick it.";
    let mut main = vec![
        page::page_title(&m.name),
        page::stand(None, &format!("{}.", m.counts)),
        text(said)
            .font(t.t_lead)
            .color(t.ink)
            .wrap()
            .max_w(page::MEASURE),
    ];
    main.extend(m.crews.iter().map(|(said, person, theirs)| {
        col()
            .key(format!("crew-{}", person.id))
            .role("region")
            .label(said.clone())
            .w_full()
            .mt(t.sp_4)
            .child(who(person, true))
            .children((!theirs.is_empty()).then(|| agents(theirs)))
    }));
    if !m.whole_team.is_empty() {
        main.push(
            col()
                .key("crew-team")
                .role("region")
                .label("Works for the whole team")
                .w_full()
                .child(page::section_head("Also here", "works for the whole team"))
                .child(agents(&m.whole_team)),
        );
    }
    if m.team.is_some() {
        if m.no_agents {
            let none = "No agents yet — type @claude in any conversation";
            main.push(text(none).font(t.t_meta).color(t.ink_3).wrap().mt(t.sp_3));
        }
        main.extend(workflows);
    }
    let button = |key: &str, label: String| controls::btn(Kind::Plain, Size::Normal, key, &label);
    let add = button("team-add-someone", format!("Add someone to {}", m.name))
        .on_press(State::add_someone);
    let talk = m.team.clone().map(|team| {
        let to = Page::NewConversation { team: Some(team) };
        button(
            "team-conversation",
            format!("Start a conversation in {}", m.name),
        )
        .on_press(opening(to.into()))
    });
    main.push(
        row()
            .gap(t.sp_2)
            .mt(t.sp_5)
            .max_w(page::MEASURE)
            .child(add.shrink())
            .children(talk.map(|b| b.shrink())),
    );
    page::column(main)
}

/// "Runs its agents:" with who, and for your own team the list to change it.
fn runner(m: &Rc<Model>, problem: Option<&str>) -> Option<El> {
    let (id, name) = m.runner.as_ref()?;
    let team = m.team.clone()?;
    let lead = "Runs its agents:";
    let mut line = if m.yours {
        let people: Vec<_> = m
            .crews
            .iter()
            .map(|(_, p, _)| (p.id.as_str(), p.name.as_str()))
            .collect();
        let button = controls::select(
            "team-runner",
            "Runs its agents",
            id.as_deref().unwrap_or_default(),
            &people,
            move |s: &mut State, person, _| s.set_runner(&team, person),
        );
        col().child(page::fact_with(lead, button).items_center())
    } else {
        col().child(page::fact(&format!("{lead} {name}")))
    };
    if let Some(problem) = problem {
        line = line.child(crate::design::compose::problem(problem).key("team-problem"));
    }
    Some(line.key("runs"))
}

fn info_box(m: &Rc<Model>, problem: Option<&str>, removed: Option<&Removed>) -> El {
    let facts = [page::fact(&m.counts)]
        .into_iter()
        .chain(runner(m, problem));
    let plugins = m.plugins.iter().map(|(id, name, said)| {
        let to = Page::Plugin {
            id: id.clone(),
            team: Some(m.name.clone()),
        };
        page::pair_go(format!("plugin-{id}"), name, Some(said)).on_press(opening(to.into()))
    });
    let team = m.name.clone();
    let add = controls::link("team-add-plugin", "Add a plugin")
        .on_press(move |s: &mut State, _: &mut Tx| s.add_plugin(team.clone()));
    let mut section = vec![page::tbox_title("Plugins", "ready-made agents and skills")];
    section.extend(removed.map(|removed| {
        let (team, id) = (m.name.clone(), removed.id.clone());
        let undo = page::receipt_button("team-undo", "Undo").on_press(move |s: &mut State| {
            let input = object([("id", id.as_str().into()), ("state", "enabled".into())]);
            let press = Press::Undo { team: team.clone() };
            s.change_plugin(press, input);
        });
        page::receipt(&format!("{} is removed.", removed.name), undo).key("removed")
    }));
    if m.plugins.is_empty() {
        section.push(page::none("No plugin yet."));
    }
    section.extend(plugins);
    section.push(add);
    page::tbox(
        &format!("How {} is set up", m.name),
        [
            page::tbox_head(&m.name, "Team"),
            page::tbox_facts(facts).key("facts"),
            page::tbox_sec(section).key("Plugins"),
        ],
    )
}

pub fn view(state: &State, base: El) -> El {
    let Some(open) = &state.navigation.team.open else {
        return base;
    };
    let chip = marks::chip(marks::Chip::Quiet, "Team").self_center();
    let Some((stamp, model)) = &open.model else {
        return base.child(page::detail(None, []));
    };
    if open.unavailable(model) {
        let why = match open.users.problem() {
            Some("") => NO_REASON.to_owned(),
            Some(why) => why.to_owned(),
            None => format!("There is no team called {}.", open.name),
        };
        let failed = surfaces::failed(
            "failed",
            "This team",
            &why,
            open.tried,
            |s: &mut State, _| {
                if let Some(open) = &mut s.navigation.team.open {
                    open.tried = true;
                    open.users.reload();
                }
            },
        );
        return base.child(page::detail(Some(page::detail_head([chip])), [failed]));
    }
    let head = page::detail_head([chip, page::doc_state("Its people and agents")]);
    // The accent stands for light or dark.
    let removed = state.navigation.places.history.removed();
    let version = (
        theme().accent.r.to_bits(),
        stamp,
        &open.problem,
        removed.map(|r| (&r.id, &r.name)),
        open.list.as_ref().map(|list| list.rev),
    );
    let body = rune::memo("tk-page", version, || {
        let workflows = open.list.as_ref().map(|list| {
            let you = open.me.data().and_then(|d| d.get("user"));
            let you = you.and_then(|u| string(u, "id")).unwrap_or_default();
            team_list(list, rows(Some(&open.users)), you)
        });
        page::page(
            main_column(model, workflows),
            info_box(model, open.problem.as_deref(), removed),
        )
    });
    base.child(page::detail(Some(head), [body]))
}

#[cfg(test)]
#[path = "team_tests.rs"]
mod tests;
