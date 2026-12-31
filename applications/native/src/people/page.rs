//! People.tsx `UserScreen` and `UserPage`: the page of a person or an agent. What it lists is
//! worked out when something is read or the minute turns, not for every frame.

use super::device::{self, Ask, Device};
use super::words::{self, Doing, Job, Own, Pair, RunnerButton, SelfRow};
use crate::design::{Look, controls, controls::Kind, controls::Size, marks, page, surfaces, theme};
use crate::load::{Answer, Call, Load, NO_REASON};
use crate::local::Endpoint;
use crate::route::{Page, Route};
use crate::sidebar_lists::Clock;
use crate::workflows::words::first_cased;
use crate::{
    State,
    app::Session,
    navigation::{self, Destination, Pending},
    reader::{object, string},
};
use rune::{El, Tx, col, el, text};
use serde_json::Value;
use std::{path::Path, rc::Rc, time::Duration};

/// useNow: how often ages are worked out again.
const TICK: i64 = 30_000;
const FAILED: &str = "That did not work.";
const NOT_MADE: &str = "Its document was not made.";

#[derive(Default)]
pub struct Panel {
    open: Option<Open>,
}

struct Open {
    /// The user the address names, with `me` as you.
    id: String,
    /// The address says `me`, not your id: the old app's two pages.
    me: bool,
    view: Load,
    /// The other reads, once it is known whether this is an agent.
    reads: Option<Reads>,
    model: Option<((u64, i64), Rc<Model>)>,
    /// New whenever something shown changed.
    rev: u64,
    show_done: bool,
    tried: bool,
    problem: Option<String>,
    visit: u64,
    /// The address asks for what you are told about.
    asked: bool,
    device: Device,
    /// The folders and where it runs have been asked for.
    looked: bool,
}

/// A successful write still navigates after leaving. Only this visit gets its refusal.
pub(crate) struct Writing {
    visit: u64,
    write: Write,
    pending: Option<Pending<Answer>>,
}

#[derive(Clone, Copy)]
enum Write {
    Talk,
    File,
    /// Pause, or let it work.
    Status,
    /// A switch of what you are told about.
    Follow,
}

/// What the old page reads besides the user.
struct Reads {
    users: Load,
    tasks: Load,
    /// The conversations you are in.
    mine: Load,
    /// A person's own conversations.
    theirs: Option<Load>,
    /// An agent's running sessions, own documents and workflows.
    sessions: Option<Load>,
    plugins: Load,
    documents: Option<Load>,
    workflows: Option<Load>,
    /// The documents `open_user` names and this agent’s workflow prompts.
    files: Load,
}

impl Reads {
    fn loads(&mut self) -> impl Iterator<Item = &mut Load> {
        [
            &mut self.users,
            &mut self.tasks,
            &mut self.mine,
            &mut self.files,
            &mut self.plugins,
        ]
        .into_iter()
        .chain(
            [
                &mut self.theirs,
                &mut self.sessions,
                &mut self.documents,
                &mut self.workflows,
            ]
            .into_iter()
            .flatten(),
        )
    }
}

impl Open {
    fn loads(&mut self) -> impl Iterator<Item = &mut Load> {
        std::iter::once(&mut self.view).chain(self.reads.iter_mut().flat_map(Reads::loads))
    }

    fn user(&self) -> Option<&Value> {
        self.view.data()?.get("user")
    }
}

impl Panel {
    /// What the old page's reads listen to; each read reloads only on its own.
    pub(crate) fn topics(&self, you: &str) -> Vec<String> {
        let mine = format!("user:{you}");
        if self.open.as_ref().is_none_or(|o| o.reads.is_none()) {
            return vec!["users".into(), mine];
        }
        [
            "users",
            &mine,
            "tasks",
            "conversations",
            "sessions:running",
            "documents",
        ]
        .map(str::to_owned)
        .to_vec()
    }

    pub(crate) fn changed(&mut self, topic: &str) {
        for load in self.open.iter_mut().flat_map(Open::loads) {
            load.changed(topic);
        }
    }

    pub(crate) fn reread(&mut self) {
        for load in self.open.iter_mut().flat_map(Open::loads) {
            load.reload();
        }
    }

    pub(super) fn visit(&self) -> Option<u64> {
        self.open.as_ref().map(|o| o.visit)
    }

    pub(super) fn reload_view(&mut self) {
        if let Some(open) = &mut self.open {
            open.view.reload();
        }
    }

    pub(super) fn reload_workflows(&mut self) {
        let reads = self.open.as_mut().and_then(|o| o.reads.as_mut());
        if let Some(workflows) = reads.and_then(|r| r.workflows.as_mut()) {
            workflows.reload();
        }
    }

    /// What the Edit dialog goes by.
    pub(super) fn about(&self, you: &str, clock: Clock) -> Option<About> {
        let open = self.open.as_ref()?;
        let user = open.user()?;
        let id = string(user, "id")?;
        let reads = open.reads.as_ref();
        let named = rows(reads.map(|r| &r.users));
        let file = list(open.view.data()?, "documentIds")
            .iter()
            .find(|d| string(d, "slot") == Some("agent_file"))
            .and_then(|d| string(d, "id"));
        let file = file.and_then(|file| {
            rows(reads.map(|r| &r.files))
                .iter()
                .find(|d| string(d, "id") == Some(file))
        });
        let said = |field| string(user, field).unwrap_or_default().to_owned();
        Some(About {
            id: id.to_owned(),
            name: said("name"),
            agent: string(user, "kind") == Some("ai"),
            me: id == you,
            what: said("what"),
            discipline: said("discipline"),
            edited: file.map(|doc| {
                let words = words::edited_words(Some(doc), named, you, clock);
                format!("{}.", first_cased(&words, true))
            }),
        })
    }

    /// Everyone listed, for the disciplines in use.
    pub(super) fn listed(&self) -> impl Iterator<Item = &Value> {
        let reads = self.open.as_ref().and_then(|o| o.reads.as_ref());
        let named = rows(reads.map(|r| &r.users));
        named.iter().filter(|u| !flag(u, "run"))
    }

    /// What the start dialog goes by.
    pub(super) fn reasons(&self) -> Option<Reasons> {
        let open = self.open.as_ref()?;
        let user = open.user()?;
        let id = string(user, "id")?;
        let name = string(user, "name").unwrap_or_default();
        let agent = string(user, "kind") == Some("ai");
        let workflows = rows(open.reads.as_ref().and_then(|r| r.workflows.as_ref()));
        let listed = if agent {
            words::start_rows_for_agent(name, id, workflows)
        } else {
            told(list(open.view.data()?, "follows"))
        };
        let team = list(user, "teams").first().and_then(|t| string(t, "id"));
        let ids = workflows.iter().filter_map(|w| string(w, "id"));
        Some(Reasons {
            id: id.to_owned(),
            name: name.to_owned(),
            agent,
            team: team.unwrap_or_default().to_owned(),
            rows: listed,
            workflows: ids.map(str::to_owned).collect(),
        })
    }
}

/// The user the Edit dialog is about.
pub(super) struct About {
    pub id: String,
    pub name: String,
    pub agent: bool,
    pub me: bool,
    pub what: String,
    pub discipline: String,
    /// When their instructions or About were last edited.
    pub edited: Option<String>,
}

/// Who the start dialog is about, and the reasons already there.
pub(super) struct Reasons {
    pub id: String,
    pub name: String,
    pub agent: bool,
    /// The id of the team a new reason belongs to; empty in none.
    pub team: String,
    pub rows: Vec<Pair>,
    /// The ids of the workflows there are.
    pub workflows: Vec<String>,
}

pub(crate) fn rows(load: Option<&Load>) -> &[Value] {
    load.and_then(Load::data)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}

pub(crate) fn list<'a>(value: &'a Value, field: &str) -> &'a [Value] {
    value
        .get(field)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}

fn flag(value: &Value, field: &str) -> bool {
    value.get(field).and_then(Value::as_bool) == Some(true)
}

/// The switches of what you are told about, in the old order.
fn told(follows: &[Value]) -> Vec<Pair> {
    words::told_rows(follows)
        .into_iter()
        .map(|follow| Pair {
            id: string(follow, "id").map(str::to_owned),
            paused: flag(follow, "paused"),
            ..Pair::new(words::reason_words(follow), "")
        })
        .collect()
}

/// What the page says, worked out from what was read.
struct Model {
    id: String,
    name: String,
    agent: bool,
    run: bool,
    paused: bool,
    me: bool,
    mine: bool,
    what: String,
    home: Option<String>,
    owner: Option<(String, String)>,
    stand: String,
    unwritten: bool,
    /// The agent's unfinished work, or what waits for the person.
    first: Vec<Job>,
    /// What the agent finished today, or what the person started.
    second: Vec<Job>,
    state: &'static str,
    facts: Vec<String>,
    plugin: Option<(String, String)>,
    /// You may have the runner take this agent.
    takes: bool,
    /// The conversation between you and them.
    direct: Option<String>,
    talked: Option<String>,
    starts: Vec<Pair>,
    /// Your own switches, and the sentence about what you follow.
    told: Vec<Pair>,
    follows: String,
    about: Vec<SelfRow>,
    /// Your own About is not there.
    no_file: bool,
    /// The instructions or About document, and whether it is still to be written.
    file: Option<(String, bool)>,
}

fn model(view: &Value, reads: Option<&Reads>, you: &str, clock: Clock) -> Option<Model> {
    let user = view.get("user")?;
    let id = string(user, "id")?;
    let name = string(user, "name").unwrap_or_default();
    let agent = string(user, "kind") == Some("ai");
    let me = id == you;
    let read = |f: fn(&Reads) -> Option<&Load>| rows(reads.and_then(f));
    let named = read(|r| Some(&r.users));
    let tasks = read(|r| Some(&r.tasks));
    let mine = read(|r| Some(&r.mine));
    let workflows = read(|r| r.workflows.as_ref());
    let listed = |id: &str| named.iter().find(|u| string(u, "id") == Some(id));

    let file = list(view, "documentIds")
        .iter()
        .find(|d| string(d, "slot") == Some("agent_file"))
        .and_then(|d| string(d, "id"));
    let file_doc = file.and_then(|file| {
        read(|r| Some(&r.files))
            .iter()
            .find(|d| string(d, "id") == Some(file))
    });
    let own = Own {
        user,
        you,
        users: named,
        file,
        file_doc,
        loaded: reads.is_some_and(|r| r.files.data().is_some()),
        documents: read(|r| r.documents.as_ref()),
    };
    let unwritten = own.unwritten();
    let empty = file_doc
        .and_then(|d| string(d, "body"))
        .is_none_or(|b| b.trim_matches(crate::design::content::js_space).is_empty());

    let (first, second, stand) = if agent {
        let jobs = words::agent_jobs(tasks, id, clock);
        let running = words::running_of(read(|r| r.sessions.as_ref()), tasks);
        let doing = Doing {
            paused: string(user, "status") == Some("inactive"),
            unwritten,
            running: running.get(id).map_or(&[], Vec::as_slice),
            asking: words::asking(tasks, id),
            next_run: words::next_run(workflows, id, clock.now_ms),
        };
        let stand = words::agent_stand(&doing, clock.now_ms);
        (jobs.on, jobs.done_today, stand)
    } else {
        let waiting = words::waiting_jobs(read(|r| r.theirs.as_ref()), clock.now_ms);
        let started = words::started_jobs(
            tasks,
            id,
            &words::first_names(named),
            &words::started_by(mine, id),
            clock.now_ms,
        );
        let stand = words::person_stand(&waiting, me);
        (waiting, started, stand)
    };

    let home = list(user, "teams").first().and_then(|t| string(t, "name"));
    let owner = string(user, "ownerUserId").and_then(|o| {
        let name = string(listed(o)?, "name")?;
        let said = if o == you { "You" } else { name };
        Some((o.to_owned(), said.to_owned()))
    });
    let direct = words::direct_thread(mine, you, id);
    let working = !read(|r| r.sessions.as_ref()).is_empty();
    let plugin = words::plugin_of(id, read(|r| Some(&r.plugins))).and_then(|p| {
        let name = crate::plugins::words::plugin_name(string(p, "name")?);
        Some((string(p, "id")?.to_owned(), name))
    });
    let starts = if agent {
        let mut rows = words::start_rows_for_agent(name, id, workflows);
        rows.retain(|r| !r.paused);
        rows
    } else {
        Vec::new()
    };
    Some(Model {
        id: id.into(),
        name: name.into(),
        agent,
        run: flag(user, "run"),
        paused: string(user, "status") == Some("inactive"),
        me,
        takes: agent
            && words::viewer_may_take(user, you, listed(you).map_or(&[], |u| list(u, "teams"))),
        mine: words::may_edit(user, you),
        what: string(user, "what").unwrap_or_default().into(),
        home: home.map(str::to_owned),
        owner,
        stand,
        unwritten,
        first,
        second,
        state: words::state_label(
            agent,
            string(user, "status") == Some("inactive"),
            working,
            me,
        ),
        facts: words::facts(user, you, named, clock),
        plugin,
        direct: direct.and_then(|t| string(t, "id")).map(str::to_owned),
        talked: direct.map(|t| words::last_talked(t, clock)),
        starts,
        told: if me {
            told(list(view, "follows"))
        } else {
            Vec::new()
        },
        follows: words::follow_words(list(view, "follows")),
        about: own.rows(clock),
        no_file: file_doc.is_none(),
        file: file.map(|f| (f.to_owned(), empty)),
    })
}

fn runner(profile: &Path, session: &Session, wake: &Option<rune::Waker>) -> device::To {
    device::To {
        profile: profile.to_owned(),
        boot: session.link.boot.clone(),
        wake: wake.clone().unwrap_or_else(|| std::sync::Arc::new(|| {})),
    }
}

pub(crate) fn opening(to: Route) -> impl Fn(&mut State, &mut Tx) + 'static {
    move |s: &mut State, tx: &mut Tx| {
        s.go(to.clone(), tx);
    }
}

pub(crate) fn start(
    wake: &Option<rune::Waker>,
    session: &Session,
    action: &'static str,
    input: Value,
    topics: &[&str],
) -> Load {
    let wake = wake.clone().unwrap_or_else(|| std::sync::Arc::new(|| {}));
    Load::new(&session.link, action, input.to_string(), topics, wake)
}

/// A read of documents for their names and marks, without their bodies.
pub(crate) fn start_list(
    wake: &Option<rune::Waker>,
    session: &Session,
    input: Value,
    topics: &[&str],
) -> Load {
    let wake = wake.clone().unwrap_or_else(|| std::sync::Arc::new(|| {}));
    Load::viewing(
        Some("list"),
        &session.link,
        "search_documents",
        input.to_string(),
        topics,
        wake,
    )
}

impl State {
    /// Opens `/people/<id>`. The same page keeps what was read.
    pub(crate) fn open_person(&mut self, id: String, tx: &mut Tx) {
        let Ok(session) = self.status.clone() else {
            return;
        };
        let me = id == "me";
        let id = if me { session.user.clone() } else { id };
        if self.navigation.destination == Destination::Person
            && self
                .navigation
                .person
                .open
                .as_ref()
                .is_some_and(|o| o.id == id && o.me == me)
        {
            return;
        }
        if !self.open_destination(Destination::Person, None, tx) {
            return;
        }
        tx.scroll_to_instant(page::SCROLL, 0., 0.);
        let input = if id == session.user {
            object([])
        } else {
            object([("id", id.as_str().into())])
        };
        let mine = format!("user:{}", session.user);
        let view = start(&self.wake, &session, "open_user", input, &["users", &mine]);
        self.navigation.person.open = Some(Open {
            id,
            me,
            view,
            reads: None,
            model: None,
            rev: crate::work::next_rev(),
            show_done: false,
            tried: false,
            problem: None,
            visit: crate::work::next_rev(),
            asked: false,
            device: Device::default(),
            looked: false,
        });
    }

    /// Starts the lists once, then keeps the document query in step with the user and workflows.
    fn read_person(open: &mut Open, session: &Session, wake: &Option<rune::Waker>, profile: &Path) {
        let Some(view) = open.view.data() else {
            return;
        };
        let Some(user) = view.get("user") else {
            return;
        };
        let run = flag(user, "run");
        let ai = run || string(user, "kind") == Some("ai");
        if ai && !open.looked {
            open.looked = true;
            if let Some(id) = string(user, "id") {
                let to = runner(profile, session, wake);
                if !run {
                    open.device.ask(to.clone(), id, Ask::State);
                }
                open.device.ask(to, id, Ask::List);
            }
        }
        if run {
            return;
        }
        let Some(id) = string(user, "id") else {
            return;
        };
        let agent = string(user, "kind") == Some("ai");
        let workflows = rows(open.reads.as_ref().and_then(|r| r.workflows.as_ref()));
        let documents = list(view, "documentIds")
            .iter()
            .filter_map(|d| string(d, "id"));
        let prompts = words::agent_steps(workflows, id)
            .filter_map(|(_, step)| string(step, "documentId"))
            .filter(|id| agent && !id.is_empty());
        let ids = documents.chain(prompts).map(Value::from).collect();
        let files = object([("ids", Value::Array(ids))]);
        if let Some(reads) = &mut open.reads {
            reads.files.set_input(files);
            return;
        }
        let read = |action, input, topics: &[&str]| start(wake, session, action, input, topics);
        let id = || Value::from(id);
        let reads = Reads {
            users: read(
                "search_users",
                object([("runs", true.into())]),
                &["users", "tasks"],
            ),
            tasks: read("search_tasks", object([]), &["tasks"]),
            mine: read("search_threads", object([]), &["conversations"]),
            theirs: (!agent).then(|| {
                let input = object([("member", id())]);
                read("search_threads", input, &["conversations"])
            }),
            sessions: agent.then(|| {
                let input = object([("agentId", id()), ("state", "running".into())]);
                read("search_sessions", input, &["sessions:running"])
            }),
            plugins: read("search_plugins", object([]), &[]),
            documents: agent.then(|| {
                let input = object([("scopeKind", "user".into())]);
                start_list(wake, session, input, &["documents"])
            }),
            workflows: agent
                .then(|| read("search_workflows", object([("agentId", id())]), &[])),
            files: read("search_documents", files, &["documents"]),
        };
        open.reads = Some(reads);
    }

    pub(crate) fn poll_person(&mut self, tx: &mut Tx) -> bool {
        let Ok(session) = &self.status else {
            return false;
        };
        let clock = self.clock();
        let start = matches!(
            &self.navigation.places.history.current().page,
            Page::Person { open: Some(open), .. } if open == "start"
        );
        let Some(open) = &mut self.navigation.person.open else {
            return false;
        };
        let mut changed = false;
        for load in open.loads() {
            load.reconnect(&session.link);
            changed |= load.poll();
        }
        if changed {
            open.rev = crate::work::next_rev();
            Self::read_person(open, session, &self.wake, &self.profile);
        }
        let (heard, moved) = open.device.poll();
        if let Some(problem) = moved {
            open.problem = problem;
        }
        if heard {
            open.rev = crate::work::next_rev();
        }
        let stamp = (open.rev, clock.now_ms.div_euclid(TICK));
        let stale = open.model.as_ref().is_none_or(|(had, _)| *had != stamp);
        if stale && let Some(view) = open.view.data() {
            open.model = model(view, open.reads.as_ref(), &session.user, clock)
                .map(|model| (stamp, Rc::new(model)));
            if open.model.is_none() {
                open.reads = None;
                open.asked = false;
                open.device = Device::default();
                open.looked = false;
                self.navigation.dialog = None;
            }
        }
        if open.model.is_some() {
            tx.wake_after(Duration::from_millis(TICK as u64));
        }
        let changed = changed || heard || (stale && open.model.is_some());
        // The bell's link: the dialog opens once, when your page is first there to ask.
        let asked = start && open.id == session.user;
        if open.model.is_some() && asked != open.asked {
            open.asked = asked;
            if asked {
                self.open_start();
                return true;
            }
        }
        changed
    }

    pub(crate) fn poll_person_writes(&mut self, tx: &mut Tx) -> bool {
        let mut done = Vec::new();
        self.navigation.places.person_writes.retain_mut(|w| {
            let Some(answer) = Pending::poll(&mut w.pending, navigation::UNSENT) else {
                return true;
            };
            done.push((w.visit, w.write, answer));
            false
        });
        if done.is_empty() {
            return false;
        }
        for (visit, write, answer) in done {
            // The old switch says nothing: the page reads again when the server answered at all.
            if matches!(write, Write::Follow) {
                if let Some(open) = &mut self.navigation.person.open
                    && open.visit == visit
                    && matches!(answer, Ok(Some(_)))
                {
                    open.view.reload();
                }
                continue;
            }
            let problem = match answer {
                Err(unsent) => unsent.to_owned(),
                // The server did not answer: the old page stays as it is.
                Ok(None) => continue,
                Ok(Some(Err(why))) => why.unwrap_or_else(|| FAILED.into()),
                Ok(Some(Ok(_))) if matches!(write, Write::Status) => {
                    if let Some(open) = &mut self.navigation.person.open
                        && open.visit == visit
                    {
                        open.problem = None;
                        open.view.reload();
                    }
                    continue;
                }
                Ok(Some(Ok(data))) => {
                    let made = match write {
                        Write::Status | Write::Follow => None,
                        Write::Talk => data
                            .get("thread")
                            .and_then(|t| string(t, "id"))
                            .map(Route::conversation),
                        Write::File => list(&data, "documentIds")
                            .iter()
                            .find(|d| string(d, "slot") == Some("agent_file"))
                            .and_then(|d| string(d, "id"))
                            .map(|id| {
                                Page::Document {
                                    id: id.into(),
                                    edit: true,
                                }
                                .into()
                            }),
                    };
                    match made {
                        Some(route) => {
                            self.go(route, tx);
                            continue;
                        }
                        None => match write {
                            Write::File => NOT_MADE.into(),
                            _ => FAILED.into(),
                        },
                    }
                }
            };
            if let Some(open) = &mut self.navigation.person.open
                && open.visit == visit
            {
                open.problem = Some(problem);
                // The old page reads again after a refused pause.
                if matches!(write, Write::Status) {
                    open.view.reload();
                }
            }
        }
        true
    }

    fn write_person(&mut self, write: Write, action: &'static str, input: Value) {
        if !self.navigation.same_session(&self.status) {
            return self.suspend_screens();
        }
        let Some(open) = &mut self.navigation.person.open else {
            return;
        };
        let sent = self
            .status
            .as_ref()
            .ok()
            .zip(self.commands.as_ref())
            .and_then(|(session, commands)| {
                navigation::dispatch(commands, session, Call(action, input))
            });
        match sent {
            Some(pending) => self.navigation.places.person_writes.push(Writing {
                visit: open.visit,
                write,
                pending: Some(pending),
            }),
            None => {
                open.problem = Some(navigation::UNSENT.into());
            }
        }
    }

    /// People.tsx `talk`: the conversation you two already have, else a new one.
    fn talk(&mut self, them: &str, direct: Option<&str>, tx: &mut Tx) {
        if let Some(direct) = direct {
            self.go(Route::conversation(direct), tx);
            return;
        }
        let Ok(session) = &self.status else {
            return;
        };
        let members = [session.user.as_str(), them].map(Value::from).to_vec();
        let input = object([("members", Value::Array(members))]);
        self.write_person(Write::Talk, "adjust_thread", input);
    }

    /// People.tsx `openFile`: their instructions or About, made if it is not there.
    fn open_person_file(&mut self, user: &str, file: Option<&(String, bool)>, tx: &mut Tx) {
        match file {
            Some((id, edit)) => {
                let to = Page::Document {
                    id: id.clone(),
                    edit: *edit,
                };
                self.go(to.into(), tx);
            }
            None => {
                let input = object([("id", user.into()), ("identity", "".into())]);
                self.write_person(Write::File, "edit_user", input);
            }
        }
    }

    /// Asks the runner where the shown agent runs, again: the old page does on coming back.
    pub(crate) fn look_at_runner(&mut self) {
        let shown = self.agent_shown().filter(|(_, model)| !model.run);
        if let Some((to, model)) = shown {
            self.ask_runner(to, &model.id, Ask::State);
        }
    }

    /// The agent or run on the page, with where to ask about it.
    fn agent_shown(&self) -> Option<(device::To, Rc<Model>)> {
        let session = self.status.as_ref().ok()?;
        if self.navigation.destination != Destination::Person
            || !self.navigation.same_session(&self.status)
        {
            return None;
        }
        let (_, model) = self.navigation.person.open.as_ref()?.model.as_ref()?;
        model
            .agent
            .then(|| (runner(&self.profile, session, &self.wake), model.clone()))
    }

    fn ask_runner(&mut self, to: device::To, agent: &str, ask: Ask) {
        if let Some(open) = &mut self.navigation.person.open {
            open.device.ask(to, agent, ask);
        }
    }

    fn move_here(&mut self) {
        if let Some((to, model)) = self.agent_shown() {
            self.ask_runner(to, &model.id, Ask::Take(model.name.clone()));
        }
    }

    fn remove_folder(&mut self, name: String) {
        if let Some((to, model)) = self.agent_shown() {
            self.ask_runner(to, &model.id, Ask::Remove(name));
        }
    }

    /// The Mac's folder question. What is picked is linked even when the page was left meanwhile.
    fn add_folder(&mut self, tx: &mut Tx) {
        let Some((_, model)) = self.agent_shown() else {
            return;
        };
        let visit = self.navigation.person.visit();
        let asked = self.status.clone();
        let options = rune::FileDialogOptions {
            title: "Add a folder to this agent's space".into(),
            confirm_label: Some("Add Folder".into()),
            ..Default::default()
        };
        tx.open_folder(options, move |s: &mut State, picked, _| {
            let path = match picked {
                Ok(Some(path)) => path,
                Ok(None) => return,
                // No window to ask in: the folders' own problem line says why.
                Err(why) => {
                    if s.navigation.person.visit() == visit
                        && let Some(open) = &mut s.navigation.person.open
                    {
                        open.device.problem = Some(why.to_string());
                        // Or the page is not drawn again.
                        open.rev = crate::work::next_rev();
                    }
                    return;
                }
            };
            let (Ok(then), Ok(now)) = (&asked, &s.status) else {
                return;
            };
            if then.link.workspace != now.link.workspace || then.user != now.user {
                return;
            }
            let to = runner(&s.profile, now, &s.wake);
            let ask = Ask::Add(path.to_string_lossy().into_owned());
            if s.navigation.person.visit() == visit {
                s.ask_runner(to, &model.id, ask);
            } else {
                Device::default().ask(to, &model.id, ask);
            }
        });
    }

    /// The Edit dialog's way to their instructions or About.
    pub(super) fn open_own_file(&mut self, tx: &mut Tx) {
        let open = self.navigation.person.open.as_ref();
        if let Some((_, model)) = open.and_then(|o| o.model.as_ref()) {
            let model = model.clone();
            self.open_person_file(&model.id, model.file.as_ref(), tx);
        }
    }
}

/// app.css `.jobs`.
fn jobs(items: &[Job]) -> El {
    let t = theme();
    col()
        .gap(t.sp_2)
        .w_full()
        .max_w(560.) // app.css .jobs
        .children(items.iter().map(|job| {
            let mark = match job.needs {
                Some(need) => marks::NodeMark::Need(need),
                None if job.done => marks::NodeMark::Done,
                None => marks::NodeMark::Open,
            };
            let node = marks::Node {
                mark,
                title: &job.title,
                words: &job.words,
                ..Default::default()
            };
            marks::node(format!("job-{}", job.id), node).on_press(opening(job.href.clone()))
        }))
}

fn section(title: &str, items: &[Job], none: &str) -> impl Iterator<Item = El> {
    let head = page::section_head(title, &items.len().to_string());
    let empty = items
        .is_empty()
        .then(|| page::none(none).key(format!("empty-{title}")));
    std::iter::once(head).chain(empty).chain([jobs(items)])
}

/// People.tsx `Section`: a part of the box, with its rows and what may be added to it.
fn box_section(title: &str, sub: &str, rows: Vec<El>, none: Option<&str>, add: Option<El>) -> El {
    let none = rows.is_empty().then(|| none.map(page::none)).flatten();
    page::tbox_sec(
        std::iter::once(page::tbox_title(title, sub))
            .chain(none)
            .chain(rows)
            .chain(add),
    )
    .key(title.to_owned())
}

fn pair(key: String, what: &str, why: &str, href: Option<&Route>) -> El {
    let why = (!why.is_empty()).then_some(why);
    match href {
        Some(to) => page::pair_go(key, what, why).on_press(opening(to.clone())),
        None => page::pair(what, why, true),
    }
}

fn main_column(m: &Rc<Model>, show_done: bool) -> El {
    let team = m.home.iter().map(|home| {
        let to = Page::Team { name: home.clone() };
        page::crumb("crumb-team", home).on_press(opening(to.into()))
    });
    let owner = m.owner.iter().map(|(id, said)| {
        page::crumb("crumb-owner", said).on_press(opening(Route::person(id.clone())))
    });
    let here = if m.me { "You" } else { &m.name };
    let face = if m.agent {
        marks::Face::Other
    } else {
        marks::Face::Person
    };
    let avatar = marks::avatar(face, &marks::initials(&m.name), marks::AvatarSize::Title);
    let mut main = vec![
        page::crumbs("Where you are", team.chain(owner), here),
        page::who_title(avatar, &m.name),
        page::stand(None, &m.stand),
    ];
    if m.unwritten && m.mine {
        let advice = format!(
            "{} has no instructions yet. They are a document: who it is and how it should work.",
            m.name
        );
        let file = m.clone();
        let write = controls::btn(
            Kind::Accent,
            Size::Small,
            "person-write",
            "Write its instructions",
        )
        .on_press(move |s: &mut State, tx: &mut Tx| {
            s.open_person_file(&file.id, file.file.as_ref(), tx);
        });
        main.push(surfaces::hint(&advice, [write]).key("instructions-hint"));
    }
    if m.agent {
        let none = format!(
            "Nothing yet. Hand it a task, or mention @{} in a thread.",
            m.name
        );
        main.extend(section("On now", &m.first, &none));
        if !m.second.is_empty() {
            let said = format!("{} more, done today", m.second.len());
            main.push(
                controls::link("person-done", &said).on_press(|s: &mut State| {
                    if let Some(open) = &mut s.navigation.person.open {
                        open.show_done = !open.show_done;
                    }
                }),
            );
        }
        if show_done {
            main.push(jobs(&m.second));
        }
    } else {
        let who = m.name.split(' ').next().unwrap_or(&m.name);
        let whom = if m.me { "you" } else { who };
        main.extend(section(
            &format!("Waiting for {whom}"),
            &m.first,
            "Nothing waits here.",
        ));
        let none = format!(
            "Nothing under way that {} started.",
            if m.me { "you" } else { "they" }
        );
        main.extend(section(&format!("Started by {whom}"), &m.second, &none));
    }
    page::column(main)
}

/// People.tsx `FolderSection`, on an agent's box and on a run's page.
fn folders(title: El, device: &Device, mine: bool) -> El {
    let none = device
        .folders
        .is_empty()
        .then(|| page::none("No folders linked yet."));
    let rows = device.folders.iter().map(|name| {
        let remove = mine.then(|| {
            let folder = name.clone();
            controls::link(format!("folder-remove-{name}"), "Remove")
                .on_press(move |s: &mut State| s.remove_folder(folder.clone()))
        });
        page::folder_row(name, remove)
    });
    let problem = device.problem.as_deref().map(page::none);
    let add = mine.then(|| {
        controls::link("folder-add", "Add a folder")
            .on_press(|s: &mut State, tx: &mut Tx| s.add_folder(tx))
    });
    page::tbox_sec(
        std::iter::once(title)
            .chain(none)
            .chain(rows)
            .chain(problem)
            .chain(add),
    )
    .key("folders")
}

/// People.tsx: a switch for each thing you are told about.
fn notifications(m: &Model) -> El {
    let switches = m.told.iter().map(|r| {
        let (id, follow, paused) = (m.id.clone(), r.id.clone().unwrap_or_default(), r.paused);
        // Stretched across the box, as the old column stretches its buttons.
        let switch = controls::fact_switch(format!("told-{follow}"), &r.what, !paused).w_full();
        switch.on_press(move |s: &mut State| {
            let change = object([("id", follow.as_str().into()), ("paused", (!paused).into())]);
            let change = object([("change", Value::Array(vec![change]))]);
            let input = object([("id", id.as_str().into()), ("follows", change)]);
            s.write_person(Write::Follow, "edit_user", input);
        })
    });
    let change =
        controls::link("told-change", "Change what you are told about").on_press(State::open_start);
    page::tbox_sec(
        std::iter::once(page::tbox_title("Notifications", "tell me when"))
            .chain(switches)
            .chain([change, page::none(&m.follows)]),
    )
    .key("notifications")
}

/// People.tsx `ThisAppSection`.
fn this_app(app: Pair) -> El {
    let version = crate::version();
    let report = page::pair_go(
        "report-problem",
        "Report a problem",
        Some("Opens GitHub with your version and OS"),
    )
    .href(words::report_problem_url(version, "darwin"));
    page::tbox_sec([
        page::tbox_title("This app", ""),
        page::pair(&app.what, Some(&app.why), true),
        page::pair(&format!("Version {version}"), None, true),
        report,
    ])
    .key("this-app")
}

fn looks(chosen: Look) -> El {
    let chips = Look::ALL.map(|look| {
        let key = format!("look-{}", look.label());
        controls::chip(key, look.label(), look == chosen).on_press(move |s: &mut State| {
            s.look = look;
            look.save(&s.profile);
        })
    });
    page::tbox_sec([
        page::tbox_title("Looks", ""),
        controls::chips().children(chips),
    ])
    .key("looks")
}

/// What your box says of this Mac.
#[derive(Clone, Copy, PartialEq)]
struct Here<'a> {
    look: Look,
    endpoint: &'a Endpoint,
}

fn info_box(m: &Rc<Model>, problem: Option<&str>, device: &Device, here: Here) -> El {
    let mut parts = vec![page::tbox_head(&m.name, m.state)];
    let mut acts = Vec::new();
    if !m.me {
        let model = m.clone();
        acts.push(
            controls::btn(
                Kind::Accent,
                Size::Small,
                "person-talk",
                "Open conversation",
            )
            .on_press(move |s: &mut State, tx: &mut Tx| {
                s.talk(&model.id, model.direct.as_deref(), tx);
            }),
        );
    }
    if m.mine {
        acts.push(
            controls::btn(Kind::Plain, Size::Small, "person-edit", "Edit")
                .on_press(State::edit_person),
        );
    }
    if m.mine && m.agent {
        let said = if m.paused { "Let it work" } else { "Pause" };
        let (id, paused) = (m.id.clone(), m.paused);
        acts.push(
            controls::btn(Kind::Plain, Size::Small, "person-pause", said).on_press(
                move |s: &mut State| {
                    let status = if paused { "active" } else { "inactive" };
                    let input = object([("id", id.as_str().into()), ("status", status.into())]);
                    s.write_person(Write::Status, "edit_user", input);
                },
            ),
        );
    }
    let runner = device
        .runner
        .filter(|_| m.takes)
        .and_then(|(held, moved)| words::runner_button(true, held, moved));
    if runner.is_some() {
        acts.push(
            controls::btn(Kind::Plain, Size::Small, "person-move", "Move here")
                .on_press(State::move_here),
        );
    }
    if !acts.is_empty() {
        parts.push(page::tbox_acts(acts));
    }
    if runner == Some(RunnerButton::MovedAway) {
        let said = format!("{} now lives on another computer.", m.name);
        parts.push(page::none(&said).key("person-moved"));
    }
    parts.extend(problem.map(|p| crate::design::compose::problem(p).key("person-problem")));
    let mut facts: Vec<El> = m.facts.iter().map(|f| page::fact(f)).collect();
    facts.extend(m.plugin.iter().map(|(id, name)| {
        let to = Page::Plugin {
            id: id.clone(),
            team: m.home.clone(),
        };
        let said = format!("Came with the plugin {name}");
        el().role("listitem")
            .child(page::tbox_link("person-plugin", &said).on_press(opening(to.into())))
    }));
    facts.extend(m.talked.iter().map(|t| page::fact(t)));
    parts.push(page::tbox_facts(facts).key("facts"));

    if m.agent {
        let rows = m
            .starts
            .iter()
            .map(|r| page::pair(&r.what, Some(&r.why), true));
        let add = m.mine.then(|| {
            controls::link("person-add-start", "Add a time or an event").on_press(State::open_start)
        });
        parts.push(box_section(
            "Starts working when",
            "",
            rows.collect(),
            Some("Only when someone hands it a task or names it in a thread."),
            add,
        ));
    }
    if m.me {
        parts.push(notifications(m));
    }
    let title = if m.agent {
        "Instructions, skills and memory"
    } else {
        "About"
    };
    let about = m.about.iter().enumerate().map(|(i, r)| {
        pair(
            format!("about-{i}"),
            &r.pair.what,
            &r.pair.why,
            r.href.as_ref(),
        )
    });
    let none = (!m.me).then_some("Nothing written yet.");
    let add = (!m.agent && m.me && m.no_file).then(|| {
        let model = m.clone();
        controls::link("person-write", "Write what agents should know about you").on_press(
            move |s: &mut State, tx: &mut Tx| {
                s.open_person_file(&model.id, model.file.as_ref(), tx);
            },
        )
    });
    parts.push(box_section(title, "", about.collect(), none, add));
    if m.agent {
        parts.push(folders(page::tbox_title("Folders", ""), device, m.mine));
    }
    if m.me {
        parts.push(this_app(words::lives(here.endpoint)));
        parts.push(looks(here.look));
    }
    page::tbox(&format!("How {} is set up", m.name), parts)
}

impl State {
    pub(crate) fn on_your_page(&self) -> bool {
        let open = self.navigation.person.open.as_ref();
        self.navigation.destination == Destination::Person
            && open.is_some_and(|o| self.status.as_ref().is_ok_and(|s| s.user == o.id))
    }
}

pub fn view(state: &State, base: El) -> El {
    let Some(open) = &state.navigation.person.open else {
        return base;
    };
    let chip = |kind: &str| marks::chip(marks::Chip::Quiet, kind).self_center();
    if let Some(why) = open.view.problem()
        && open.view.data().is_none()
    {
        let why = if why.is_empty() { NO_REASON } else { why };
        let failed = surfaces::failed(
            "failed",
            "This page",
            why,
            open.tried,
            |s: &mut State, _| {
                if let Some(open) = &mut s.navigation.person.open {
                    open.tried = true;
                    open.view.reload();
                }
            },
        );
        let head = page::detail_head([chip("Person")]);
        return base.child(page::detail(Some(head), [failed]));
    }
    let Some((stamp, model)) = &open.model else {
        return base.child(page::detail(None, []));
    };
    if model.run {
        let t = theme();
        let said = text("Runs appear on tasks and in conversations.")
            .font(t.t_body)
            .color(t.ink)
            .wrap();
        // Outside the box the old heading is a plain one: the body's words, bold.
        let bold = t.heading();
        let title = text("Folders")
            .font(bold)
            .color(t.ink)
            .role("heading")
            .level(4)
            .wrap();
        let folders = folders(title, &open.device, model.mine);
        return base.child(page::detail(None, [said, folders]));
    }
    let kind = if model.agent { "Agent" } else { "Person" };
    let what = (!model.what.is_empty()).then(|| page::doc_state(&model.what));
    let parts = std::iter::once(chip(kind)).chain(what);
    // The owner's extra: a signed-in person changes workspace from their own page. It takes no
    // height, so that the page stands where the old one does.
    #[cfg(target_os = "macos")]
    let parts = parts.chain(crate::onboarding::switcher(state).map(|button| {
        rune::row()
            .grow(1.)
            .h(0.)
            .justify_end()
            .items_center()
            .child(button)
    }));
    let head = page::detail_head(parts);
    let Ok(session) = &state.status else {
        return base;
    };
    let here = Here {
        look: state.look,
        endpoint: &session.link.endpoint,
    };
    // The accent stands for light or dark.
    let version = (
        theme().accent.r.to_bits(),
        state.look.label(),
        &session.link.endpoint,
        stamp,
        open.show_done,
        &open.problem,
    );
    let body = rune::memo("tk-page", version, || {
        page::page(
            main_column(model, open.show_done),
            info_box(model, open.problem.as_deref(), &open.device, here),
        )
    });
    base.child(page::detail(Some(head), [body]))
}

#[cfg(test)]
#[path = "page_tests.rs"]
mod tests;
