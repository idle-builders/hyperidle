//! The people pages, worked out from what the server says (people-page.ts, agent-state-label.ts and
//! what People.tsx says from data): who is in a team, what waits on someone, what they are doing
//! now, and the words for how they are set up. Rows are the server's JSON; the time is passed in.

use crate::design::icons::Need;
use crate::local::Endpoint;
use crate::reader::list;
use crate::reader::{parse_iso_ms, string};
use crate::route::{self, Page, Route};
use crate::sidebar_lists::{
    Clock, Names, Paused, age, month_and_day, need_words, pause_words, short_name,
};
use crate::workflows::words::{agent_trigger, event_words, filled, first_cased};
use hyperidle_domain::sort;
use hyperidle_domain::{PERSON_REASONS, needs};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;
const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// A line in a box: what it is, and a few words about it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pair {
    pub what: String,
    pub why: String,
    /// Built in: it cannot be switched off.
    pub fixed: bool,
    /// What a switch on the row changes.
    pub id: Option<String>,
    pub paused: bool,
}

impl Pair {
    pub fn new(what: impl Into<String>, why: impl Into<String>) -> Self {
        Self {
            what: what.into(),
            why: why.into(),
            ..Self::default()
        }
    }
}

/// A row in someone's list: a task, a review or a question, opening its page.
#[derive(Clone, Debug, PartialEq)]
pub struct Job {
    pub id: String,
    pub title: String,
    pub words: String,
    /// Ticked; otherwise an open circle, unless a person is needed.
    pub done: bool,
    pub needs: Option<Need>,
    pub href: Route,
}

fn flag(value: &Value, field: &str) -> bool {
    value.get(field).and_then(Value::as_bool) == Some(true)
}

fn null(value: &Value, field: &str) -> bool {
    value.get(field).is_some_and(Value::is_null)
}

fn text<'a>(value: &'a Value, field: &str) -> &'a str {
    string(value, field).unwrap_or("")
}

/// doc-page.ts `disciplinesOf`: every discipline someone has or a document is marked for, once
/// each, ignoring case.
pub fn disciplines_of<'a>(rows: impl IntoIterator<Item = &'a Value>) -> Vec<String> {
    let mut by_key: Vec<(String, &str)> = Vec::new();
    for said in rows.into_iter().filter_map(|row| string(row, "discipline")) {
        let key = said.to_lowercase();
        if !said.is_empty() && !by_key.iter().any(|(had, _)| *had == key) {
            by_key.push((key, said));
        }
    }
    by_key.sort_by(|a, b| sort::names(&a.0, &b.0));
    by_key
        .into_iter()
        .map(|(_, said)| said.to_owned())
        .collect()
}

/// "A", "A and B", "A, B and C".
pub fn join_words(words: &[impl AsRef<str>]) -> String {
    let words: Vec<&str> = words.iter().map(AsRef::as_ref).collect();
    match words.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        Some((only, _)) => (*only).to_owned(),
        None => String::new(),
    }
}

/// The day on the Mac's calendar, counted from 1970.
fn local_day(at_ms: i64, clock: Clock) -> i64 {
    (at_ms + (clock.utc_offset_secs)(at_ms) * 1000).div_euclid(DAY)
}

/// "3 July"; nothing for no time.
pub fn since_words(at: &str, clock: Clock) -> Option<String> {
    let (month, day) = month_and_day(local_day(parse_iso_ms(at)?, clock));
    Some(format!("{day} {}", MONTHS[month]))
}

/// "12 min", "6h", "2 days": how long something has been as it is; nothing for no time.
pub fn for_words(at: &str, now_ms: i64) -> Option<String> {
    let ms = (now_ms - parse_iso_ms(at)?).max(0);
    let round = |by: i64| (ms + by / 2) / by;
    Some(if ms < HOUR {
        format!("{} min", round(MINUTE).max(1))
    } else if ms < DAY {
        format!("{}h", round(HOUR))
    } else {
        match round(DAY) {
            1 => "1 day".into(),
            days => format!("{days} days"),
        }
    })
}

/// "Needs input · 2h", without the time and its dot when there is none.
fn how_long(what: &str, at: &str, now_ms: i64) -> String {
    match for_words(at, now_ms) {
        Some(long) => format!("{what} · {long}"),
        None => what.to_owned(),
    }
}

fn live(user: &Value) -> bool {
    text(user, "status") != "retired"
}

fn in_team(user: &Value, team: &str) -> bool {
    list(user, "teams")
        .iter()
        .any(|t| string(t, "id") == Some(team))
}

/// The people in a team, you last, each with the agents that work for them in it; then the agents
/// that work for the whole team.
pub struct Crew<'a> {
    pub crews: Vec<(&'a Value, Vec<&'a Value>)>,
    pub whole_team: Vec<&'a Value>,
}

impl Crew<'_> {
    pub fn agents(&self) -> usize {
        self.crews.iter().map(|c| c.1.len()).sum::<usize>() + self.whole_team.len()
    }
}

pub fn crew_of<'a>(users: &'a [Value], team: &str, you: &str) -> Crew<'a> {
    let here = || users.iter().filter(|u| live(u) && in_team(u, team));
    let mut people: Vec<&Value> = here().filter(|u| text(u, "kind") == "human").collect();
    people.sort_by(|a, b| {
        (text(a, "id") == you)
            .cmp(&(text(b, "id") == you))
            .then_with(|| sort::names(text(a, "name"), text(b, "name")))
    });
    let agents: Vec<&Value> = here()
        .filter(|u| text(u, "kind") == "ai" && !flag(u, "run"))
        .collect();
    Crew {
        crews: people
            .into_iter()
            .map(|person| {
                let theirs = agents
                    .iter()
                    .filter(|a| string(a, "ownerUserId") == string(person, "id"))
                    .copied()
                    .collect();
                (person, theirs)
            })
            .collect(),
        whole_team: agents
            .iter()
            .filter(|a| null(a, "ownerUserId"))
            .copied()
            .collect(),
    }
}

/// "1 person and 2 agents".
pub fn count_words(people: usize, agents: usize) -> String {
    format!(
        "{people} {} and {agents} {}",
        if people == 1 { "person" } else { "people" },
        if agents == 1 { "agent" } else { "agents" }
    )
}

/// The two reasons every agent and person page starts with.
fn always(name: &str) -> [Pair; 2] {
    let fixed = |what: String, why: &str| Pair {
        fixed: true,
        ..Pair::new(what, why)
    };
    [
        fixed(format!("Someone mentions @{name}"), "it joins that thread"),
        fixed(
            "A task is handed to it".into(),
            "it starts when a session is free",
        ),
    ]
}

/// What a follow is about, in words.
pub fn reason_words(follow: &Value) -> &'static str {
    filled(follow, "event").map_or("", event_words)
}

/// The steps an agent does, each with its workflow.
pub(super) fn agent_steps<'a>(
    workflows: &'a [Value],
    agent: &'a str,
) -> impl Iterator<Item = (&'a Value, &'a Value)> {
    workflows.iter().flat_map(move |workflow| {
        list(workflow, "steps")
            .iter()
            .filter(move |step| {
                step.get("who").is_some_and(|who| {
                    string(who, "type") == Some("agent") && string(who, "agentId") == Some(agent)
                })
            })
            .map(move |step| (workflow, step))
    })
}

/// The reasons an agent starts, from the workflow steps it does.
pub fn start_rows_for_agent(name: &str, agent: &str, workflows: &[Value]) -> Vec<Pair> {
    let steps = agent_steps(workflows, agent).map(|(workflow, step)| {
        let when = agent_trigger(step, list(workflow, "steps"));
        Pair {
            id: string(workflow, "id").map(str::to_owned),
            paused: flag(workflow, "paused"),
            ..Pair::new(when, format!("it starts “{}”", text(workflow, "name")))
        }
    });
    always(name).into_iter().chain(steps).collect()
}

/// The soonest scheduled step this agent does: the workflow's name, and when, in words.
pub fn next_run(workflows: &[Value], agent: &str, now_ms: i64) -> Option<(String, String)> {
    let (workflow, at) = agent_steps(workflows, agent)
        .filter(|(workflow, step)| {
            !null(step, "schedule") && !null(step, "nextRunAt") && !flag(workflow, "paused")
        })
        .map(|(workflow, step)| (workflow, text(step, "nextRunAt")))
        .min_by(|a, b| sort::names(a.1, b.1))?;
    if at.is_empty() {
        return None;
    }
    let title = text(workflow, "name").to_owned();
    let Some(at) = parse_iso_ms(at) else {
        return Some((title, String::new()));
    };
    let ms = at - now_ms;
    let mins = (ms + MINUTE / 2).div_euclid(MINUTE);
    let in_words = |n: i64, unit: &str| format!("in {n} {unit}{}", if n == 1 { "" } else { "s" });
    let when = if mins < 1 {
        "now".into()
    } else if mins < 60 {
        in_words(mins, "minute")
    } else if mins < 1440 {
        in_words((mins + 30) / 60, "hour")
    } else {
        in_words((mins + 720) / 1440, "day")
    };
    Some((title, when))
}

fn need_of(task: &Value) -> Option<needs::Need> {
    match string(task, "need")? {
        "stuck" => Some(needs::Need::Stuck),
        "input" => Some(needs::Need::Input),
        "review" => Some(needs::Need::Review),
        _ => None,
    }
}

fn paused_of(task: &Value) -> Option<Paused> {
    match string(task, "paused")? {
        "hold" => Some(Paused::Hold),
        "stopped" => Some(Paused::Stopped),
        _ => None,
    }
}

fn marked(need: Option<needs::Need>) -> Option<Need> {
    need.map(|n| match n {
        needs::Need::Review => Need::Review,
        _ => Need::Input,
    })
}

/// How a task reads in someone's list: waiting on a person, paused, or how far it is.
fn task_words(task: &Value, now_ms: i64) -> String {
    if let Some(paused) = paused_of(task) {
        return pause_words(paused).into();
    }
    if let Some(need) = need_of(task) {
        return how_long(need_words(need), text(task, "updatedAt"), now_ms);
    }
    match text(task, "state") {
        "proposed" | "accepted" | "hold" => "Waits",
        "in_progress" => "Under way",
        "done" => "Done",
        _ => "Stopped",
    }
    .into()
}

fn by_id(tasks: &[Value]) -> HashMap<&str, &Value> {
    tasks.iter().map(|t| (text(t, "id"), t)).collect()
}

fn parent<'a>(task: &Value, tasks: &HashMap<&str, &'a Value>) -> Option<&'a Value> {
    tasks.get(filled(task, "parentTaskId")?).copied()
}

/// Where a task opens: its root's page, with the part picked.
fn task_href(task: &Value, tasks: &HashMap<&str, &Value>) -> Route {
    let mut root = task;
    // A ring of parents would never end; no chain is longer than the list.
    for _ in 0..tasks.len() {
        let Some(up) = parent(root, tasks) else { break };
        root = up;
    }
    let id = text(task, "id");
    if text(root, "id") == id {
        Route::task(id)
    } else {
        Page::Task {
            id: text(root, "id").into(),
            part: Some(id.into()),
        }
        .into()
    }
}

fn open(task: &Value) -> bool {
    !matches!(text(task, "state"), "done" | "killed")
}

fn job(task: &Value, words: String, tasks: &HashMap<&str, &Value>) -> Job {
    Job {
        id: text(task, "id").into(),
        title: text(task, "title").into(),
        words,
        done: false,
        needs: marked(need_of(task)),
        href: task_href(task, tasks),
    }
}

/// An agent's page: its own tasks not finished, those that need a person first; and those it
/// finished today.
pub struct AgentJobs {
    pub on: Vec<Job>,
    pub done_today: Vec<Job>,
}

pub fn agent_jobs(tasks: &[Value], agent: &str, clock: Clock) -> AgentJobs {
    let all = by_id(tasks);
    let mine: Vec<&Value> = tasks
        .iter()
        .filter(|t| string(t, "ownerAgentId") == Some(agent))
        .collect();
    // A parent is only a list of its parts here; the parts are the work.
    let parents: HashSet<&str> = mine
        .iter()
        .filter_map(|t| string(t, "parentTaskId"))
        .collect();
    let mut on: Vec<Job> = mine
        .iter()
        .filter(|t| open(t) && !parents.contains(text(t, "id")))
        .map(|t| job(t, task_words(t, clock.now_ms), &all))
        .collect();
    on.sort_by_key(|j| j.needs.is_none());
    let today = local_day(clock.now_ms, clock);
    let done_today = mine
        .iter()
        .filter(|t| text(t, "state") == "done")
        .filter(|t| {
            string(t, "completedAt")
                .and_then(parse_iso_ms)
                .is_some_and(|at| local_day(at, clock) == today)
        })
        .map(|t| {
            let at = string(t, "completedAt").unwrap_or_else(|| text(t, "updatedAt"));
            Job {
                id: text(t, "id").into(),
                title: text(t, "title").into(),
                words: for_words(at, clock.now_ms)
                    .map_or_else(|| "Done".into(), |long| format!("Done · {long} ago")),
                done: true,
                needs: None,
                href: Route::task(text(t, "id")),
            }
        })
        .collect();
    AgentJobs { on, done_today }
}

/// The conversations with a question or a review for someone, and which of the two.
pub fn waiting(threads: &[Value]) -> impl Iterator<Item = (&Value, Need)> {
    let asking = threads.iter().filter(|t| !null(t, "need"));
    asking.map(|t| (t, marked(need_of(t)).unwrap_or(Need::Input)))
}

/// What waits on someone, a row for each conversation.
pub fn waiting_jobs(threads: &[Value], now_ms: i64) -> Vec<Job> {
    waiting(threads)
        .map(|(t, needs)| {
            let what = match need_of(t) {
                Some(needs::Need::Review) => "Review",
                Some(needs::Need::Stuck) => "Question · an agent waits",
                _ => "Question",
            };
            Job {
                id: text(t, "id").into(),
                title: text(t, "computedTitle").into(),
                words: how_long(what, text(t, "lastActiveAt"), now_ms),
                done: false,
                needs: Some(needs),
                href: Route::conversation(text(t, "id")),
            }
        })
        .collect()
}

/// The tasks someone started and that are not finished, with whose they are and how each stands.
/// `asked_in` are the conversations they started: a task an agent made there is what they asked for.
pub fn started_jobs(
    tasks: &[Value],
    person: &str,
    first_names: &Names,
    asked_in: &HashSet<&str>,
    now_ms: i64,
) -> Vec<Job> {
    let all = by_id(tasks);
    let theirs = |t: &Value| {
        string(t, "startedBy") == Some(person) || asked_in.contains(text(t, "threadId"))
    };
    let mut kids: HashMap<&str, Vec<&Value>> = HashMap::new();
    for t in tasks {
        if let Some(parent) = filled(t, "parentTaskId") {
            kids.entry(parent).or_default().push(t);
        }
    }
    fn leaves<'a>(
        task: &'a Value,
        kids: &HashMap<&str, Vec<&'a Value>>,
        depth: usize,
        out: &mut Vec<&'a Value>,
    ) {
        match kids.get(text(task, "id")) {
            Some(under) if depth > 0 => {
                for t in under {
                    leaves(t, kids, depth - 1, out);
                }
            }
            _ => out.push(task),
        }
    }
    tasks
        .iter()
        .filter(|t| theirs(t) && open(t) && !parent(t, &all).is_some_and(theirs))
        .map(|t| {
            let mut parts = Vec::new();
            if kids.contains_key(text(t, "id")) {
                leaves(t, &kids, tasks.len(), &mut parts);
            }
            let done = parts.iter().filter(|p| text(p, "state") == "done").count();
            let how = if !parts.is_empty() && need_of(t).is_none() && paused_of(t).is_none() {
                format!("{done} of {} done", parts.len())
            } else {
                task_words(t, now_ms).to_lowercase()
            };
            let owner = first_names
                .get(text(t, "ownerAgentId"))
                .map_or("Nobody", String::as_str);
            job(t, format!("{owner} · {how}"), &all)
        })
        .collect()
}

/// What an agent is doing now, in one line.
pub struct Doing<'a> {
    pub paused: bool,
    pub unwritten: bool,
    pub running: Option<Running<'a>>,
    pub asking: usize,
    /// Its next scheduled run: what it does, and when, in words.
    pub next_run: Option<(String, String)>,
}

pub fn agent_stand(doing: &Doing, now_ms: i64) -> String {
    if doing.paused {
        return "Paused. It takes no new work until you let it.".into();
    }
    if doing.unwritten {
        return "New. It has no instructions yet.".into();
    }
    if let Some(Running { title, since, more }) = doing.running {
        let more = match more {
            0 => String::new(),
            n => format!(", and {n} more"),
        };
        let since = for_words(since, now_ms)
            .map_or_else(String::new, |long| format!(", {long} in"));
        return format!("Working on “{title}”{since}{more}.");
    }
    let next = doing
        .next_run
        .as_ref()
        .map_or_else(String::new, |(title, when)| {
            let when = match when.as_str() {
                "" => String::new(),
                when => format!(", {}", first_cased(when, false)),
            };
            format!(" Its next run is “{title}”{when}.")
        });
    match doing.asking {
        0 => format!("Idle.{next}"),
        1 => format!("Idle. It waits for an answer.{next}"),
        n => format!("Idle. It waits for {n} answers.{next}"),
    }
}

/// Whether a task or thread waits for somebody's answer.
pub(super) fn asks(row: &Value) -> bool {
    matches!(string(row, "need"), Some("input" | "stuck"))
}

/// How many of an agent's tasks wait for an answer.
pub fn asking(tasks: &[Value], agent: &str) -> usize {
    tasks
        .iter()
        .filter(|t| string(t, "ownerAgentId") == Some(agent))
        .filter(|t| asks(t))
        .count()
}

/// An agent's running sessions: what the first works on, since when, and how many more there are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Running<'a> {
    pub title: &'a str,
    pub since: &'a str,
    pub more: usize,
}

/// Each agent's running sessions, from `search_sessions`.
pub fn running_of<'a>(sessions: &'a [Value], tasks: &'a [Value]) -> HashMap<&'a str, Running<'a>> {
    let mut running = HashMap::new();
    if sessions.is_empty() {
        return running;
    }
    let all = by_id(tasks);
    for s in sessions {
        running
            .entry(text(s, "agentId"))
            .and_modify(|r: &mut Running| r.more += 1)
            .or_insert_with(|| {
                let title = filled(s, "taskId")
                    .and_then(|id| all.get(id))
                    .and_then(|t| filled(t, "title"))
                    .unwrap_or("a conversation");
                let since = string(s, "startedAt")
                    .or_else(|| string(s, "queuedAt"))
                    .unwrap_or("");
                Running {
                    title,
                    since,
                    more: 0,
                }
            });
    }
    running
}

/// What waits on a person, in one line.
pub fn person_stand(waiting: impl Iterator<Item = Need>, you: bool) -> String {
    let (reviews, questions) = waiting.fold((0, 0), |(reviews, questions), need| {
        if need == Need::Review {
            (reviews + 1, questions)
        } else {
            (reviews, questions + 1)
        }
    });
    let parts: Vec<String> = [
        (reviews, "One review", "reviews"),
        (questions, "one question", "questions"),
    ]
    .into_iter()
    .filter(|(n, ..)| *n > 0)
    .map(|(n, one, many)| {
        if n == 1 {
            one.to_owned()
        } else {
            format!("{n} {many}")
        }
    })
    .collect();
    let whom = if you { "you" } else { "them" };
    if parts.is_empty() {
        return format!("Nothing waits for {whom}.");
    }
    let wait = if reviews + questions == 1 {
        "waits"
    } else {
        "wait"
    };
    format!(
        "{} {wait} for {whom}.",
        first_cased(&join_words(&parts), true)
    )
}

/// The word beside the name on a page's box.
pub fn state_label(agent: bool, paused: bool, working: bool, me: bool) -> &'static str {
    match (agent, paused, working) {
        (false, ..) if me => "You",
        (false, ..) => "Person",
        (true, true, _) => "Paused",
        (true, false, true) => "Working",
        (true, false, false) => "Idle",
    }
}

/// Whether the viewer may have the runner take this agent: theirs, or nobody's and in one of
/// their teams. The same rule as the server's key guard.
pub fn viewer_may_take(agent: &Value, viewer: &str, viewer_teams: &[Value]) -> bool {
    if string(agent, "ownerUserId") == Some(viewer) {
        return true;
    }
    null(agent, "ownerUserId")
        && viewer_teams
            .iter()
            .filter_map(|t| string(t, "id"))
            .any(|id| in_team(agent, id))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunnerButton {
    MoveHere,
    MovedAway,
}

/// Which button an agent's page shows for where it runs.
pub fn runner_button(held: bool, moved_away: bool) -> Option<RunnerButton> {
    match (held, moved_away) {
        (true, _) => None,
        (false, true) => Some(RunnerButton::MovedAway),
        (false, false) => Some(RunnerButton::MoveHere),
    }
}

/// What to say when "Move here" did not leave the agent held; `held` is none for no answer.
pub fn move_here_problem(held: Option<bool>, agent: &str) -> Option<String> {
    (held != Some(true)).then(|| format!("Could not move {agent} here. Try again."))
}

/// Who an agent works for and where, for its box. With neither it cannot run.
pub fn assignment(owner: Option<&str>, home: Option<&str>) -> (String, String) {
    let home = home.filter(|h| !h.is_empty());
    if owner.is_none_or(str::is_empty) && home.is_none() {
        return (
            "Agent".into(),
            "Not assigned to anyone. Assign it to a person or a team so it can run.".into(),
        );
    }
    let who = owner.map_or_else(|| format!("the {} team", home.unwrap_or("")), str::to_owned);
    (
        format!("Agent · works for {who}"),
        home.map_or_else(|| "In no team yet".into(), |h| format!("Team {h}")),
    )
}

/// The name of a team's default runner; none when it has none or nobody by that id is listed.
pub fn default_runner_name<'a>(id: Option<&str>, users: &'a [Value]) -> Option<&'a str> {
    let id = id.filter(|id| !id.is_empty())?;
    users
        .iter()
        .find(|u| string(u, "id") == Some(id))
        .and_then(|u| string(u, "name"))
}

/// Where the work lives. A shared workspace is named by its server.
pub fn lives(endpoint: &Endpoint) -> Pair {
    let server = match endpoint {
        Endpoint::Local(_) => None,
        Endpoint::Joined { base, .. } => crate::transport::address(base),
    };
    // As `location.host`: the port only when it is not the usual one.
    let host = server
        .filter(|url| !["localhost", "127.0.0.1", "::1"].contains(&url.bare_host()))
        .map(|url| url.host_port());
    match host {
        None => Pair::new(
            "Lives on this computer",
            "only the people on it see this work",
        ),
        Some(host) => Pair::new(
            "Lives on a shared server",
            format!("{host} · everyone sees the same work"),
        ),
    }
}

/// A bug report on GitHub with the version, the system and where the logs are.
pub fn report_problem_url(version: &str, platform: &str) -> String {
    let body = [
        &format!("**Version**: {version}"),
        &format!("**OS**: {platform}"),
        "",
        "**What happened**:",
        "",
        "**Steps to reproduce**:",
        "",
        "**Logs**: attach relevant logs from Help → Open Logs Folder in the desktop app",
    ]
    .join("\n");
    format!(
        "https://github.com/idle-builders/hyperidle/issues/new?title={}&body={}",
        route::form("Bug report"),
        route::form(&body)
    )
}

// --- What a person's or an agent's page says beyond its lists (People.tsx). ---

/// First names by id, as the page's lists name an owner.
pub fn first_names(users: &[Value]) -> Names {
    users
        .iter()
        .filter_map(|u| {
            let name = short_name(string(u, "name")?, flag(u, "run"));
            Some((string(u, "id")?.to_owned(), name.to_owned()))
        })
        .collect()
}

/// "you", the person's whole name, or "someone".
pub fn name_of<'a>(users: &'a [Value], id: &str, you: &str) -> &'a str {
    if id == you {
        return "you";
    }
    users
        .iter()
        .find(|u| string(u, "id") == Some(id))
        .and_then(|u| string(u, "name"))
        .unwrap_or("someone")
}

/// Whether you may change this page's person: yourself, your agent, or an agent of nobody's.
pub fn may_edit(user: &Value, you: &str) -> bool {
    text(user, "id") == you
        || text(user, "kind") == "ai"
            && (string(user, "ownerUserId") == Some(you) || null(user, "ownerUserId"))
}

/// The plugin an agent came with.
pub fn plugin_of<'a>(agent: &str, listings: &'a [Value]) -> Option<&'a Value> {
    listings.iter().find(|p| {
        string(p, "state") != Some("available")
            && list(p, "contributions")
                .iter()
                .any(|c| string(c, "kind") == Some("agent") && string(c, "entityId") == Some(agent))
    })
}

/// The facts at the top of a page's box, then what it says about a discipline.
pub fn facts(user: &Value, you: &str, users: &[Value], clock: Clock) -> Vec<String> {
    let agent = text(user, "kind") == "ai";
    let teams = list(user, "teams");
    let mut facts = if agent {
        let owner = filled(user, "ownerUserId")
            .filter(|id| users.iter().any(|u| string(u, "id") == Some(id)))
            .map(|id| name_of(users, id, you));
        let (who, place) = assignment(owner, teams.first().and_then(|t| string(t, "name")));
        vec![who, place]
    } else {
        let who = if text(user, "id") == you {
            "Person · you"
        } else {
            "Person"
        };
        let names: Vec<&str> = teams.iter().map(|t| text(t, "name")).collect();
        let place = match names.len() {
            0 => "In no team yet".into(),
            1 => format!("Team {}", names[0]),
            _ => format!("Teams {}", join_words(&names)),
        };
        vec![who.into(), place]
    };
    if let Some(since) = since_words(text(user, "createdAt"), clock) {
        facts.push(format!("Here since {since}"));
    }
    if let Some(discipline) = filled(user, "discipline") {
        facts.push(if agent {
            format!("Discipline {discipline} · gets the documents marked {discipline}")
        } else {
            format!("Discipline {discipline}")
        });
    }
    facts
}

/// The conversation between you and them: one you are both in, and nobody else.
pub fn direct_thread<'a>(threads: &'a [Value], you: &str, them: &str) -> Option<&'a Value> {
    threads.iter().find(|t| {
        let members = list(t, "members");
        matches!(string(t, "hostKind"), Some("user" | "agent"))
            && members.len() == 2
            && [you, them]
                .iter()
                .all(|id| members.iter().any(|m| m.as_str() == Some(id)))
    })
}

/// "You last talked 3h".
pub fn last_talked(thread: &Value, clock: Clock) -> Option<String> {
    let when = age(text(thread, "lastActiveAt"), clock);
    (!when.is_empty()).then(|| format!("You last talked {when}"))
}

/// The conversations someone started, for [`started_jobs`].
pub fn started_by<'a>(threads: &'a [Value], person: &str) -> HashSet<&'a str> {
    threads
        .iter()
        .filter(|t| string(t, "initiatorId") == Some(person))
        .filter_map(|t| string(t, "id"))
        .collect()
}

/// What you are told about: the follows with no object, the four every person has first, each
/// group by its words.
pub fn told_rows(follows: &[Value]) -> Vec<&Value> {
    let mut told: Vec<&Value> = follows
        .iter()
        .filter(|f| null(f, "objectId") && !null(f, "event"))
        .collect();
    told.sort_by(|a, b| {
        let other = |f: &&Value| !PERSON_REASONS.contains(&text(f, "event"));
        other(a)
            .cmp(&other(b))
            .then_with(|| sort::names(reason_words(a), reason_words(b)))
    });
    told
}

/// "You follow 2 tasks and 1 conversation. You follow a task or a document from its own page."
pub fn follow_words(follows: &[Value]) -> String {
    let counted: Vec<String> = [
        ("document", "document"),
        ("task", "task"),
        ("thread", "conversation"),
    ]
    .into_iter()
    .filter_map(|(kind, word)| {
        let prefix = format!("{kind}.");
        let n = follows
            .iter()
            .filter(|f| !null(f, "objectId"))
            .filter(|f| text(f, "event").starts_with(&prefix))
            .count();
        (n > 0).then(|| format!("{n} {word}{}", if n == 1 { "" } else { "s" }))
    })
    .collect();
    let some = if counted.is_empty() {
        String::new()
    } else {
        format!("You follow {}. ", join_words(&counted))
    };
    format!("{some}You follow a task or a document from its own page.")
}

/// "Maya edited it 3h ago"; empty with no document.
pub fn edited_words(doc: Option<&Value>, users: &[Value], you: &str, clock: Clock) -> String {
    doc.map_or_else(String::new, |doc| {
        let at = text(doc, "updatedAt");
        let when = if age(at, clock) == "now" {
            " just now".into()
        } else {
            for_words(at, clock.now_ms).map_or_else(String::new, |long| format!(" {long} ago"))
        };
        let who = name_of(users, text(doc, "updatedBy"), you);
        format!("{who} edited it{when}")
    })
}

/// A row of "Instructions, skills and memory" (or "About"), and the document it opens.
#[derive(Debug, PartialEq)]
pub struct SelfRow {
    pub pair: Pair,
    pub href: Option<Route>,
}

fn document(id: &str, edit: bool) -> Route {
    Page::Document {
        id: id.into(),
        edit,
    }
    .into()
}

pub struct Own<'a> {
    pub user: &'a Value,
    pub you: &'a str,
    /// Everyone, runs too.
    pub users: &'a [Value],
    /// The document in the `agent_file` slot that `open_user` names, and its row once loaded.
    pub file: Option<&'a str>,
    pub file_doc: Option<&'a Value>,
    /// The documents have loaded.
    pub loaded: bool,
    /// The documents in the person's own space.
    pub documents: &'a [Value],
}

impl Own<'_> {
    /// An agent whose instructions are still empty.
    pub fn unwritten(&self) -> bool {
        text(self.user, "kind") == "ai"
            && self.loaded
            && self
                .file_doc
                .and_then(|d| string(d, "body"))
                .is_none_or(|body| body.trim_matches(hyperidle_domain::js_space).is_empty())
    }

    pub fn rows(&self, clock: Clock) -> Vec<SelfRow> {
        let id = text(self.user, "id");
        let name = text(self.user, "name");
        let row = |what: String, why: String, href: Option<Route>| SelfRow {
            pair: Pair::new(what, why),
            href,
        };
        if text(self.user, "kind") != "ai" {
            let Some(doc) = self.file_doc else {
                return Vec::new();
            };
            let me = id == self.you;
            let what = if me {
                "About you".into()
            } else {
                format!("About {}", name.split(' ').next().unwrap_or(name))
            };
            let whom = if me { "you" } else { "them" };
            let why = format!("What agents should know when they work with {whom}");
            return vec![row(what, why, Some(document(text(doc, "id"), false)))];
        }
        let unwritten = self.unwritten();
        let why = if unwritten {
            "Not written yet".into()
        } else {
            let edited = edited_words(self.file_doc, self.users, self.you, clock);
            format!("Who {name} is and how it works · {edited}")
        };
        let mine = |slot: &'static str| {
            self.documents.iter().filter(move |d| {
                string(d, "scopeId") == Some(id) && string(d, "slot") == Some(slot)
            })
        };
        let mut rows = vec![row(
            "Instructions".into(),
            why,
            self.file.map(|f| document(f, unwritten)),
        )];
        rows.extend(mine("skill").map(|d| {
            row(
                format!("Skill · {}", text(d, "title")),
                String::new(),
                Some(document(text(d, "id"), false)),
            )
        }));
        let notes = mine("ordinary").filter(|d| null(d, "parentKind")).count();
        if notes > 0 {
            let owner = filled(self.user, "ownerUserId")
                .filter(|o| self.users.iter().any(|u| string(u, "id") == Some(o)));
            let readers = owner.map_or_else(
                || format!("{name} and the people it works for"),
                |o| format!("{} and {name}", name_of(self.users, o, self.you)),
            );
            rows.push(row(
                format!(
                    "Memory · {notes} {}",
                    if notes == 1 { "note" } else { "notes" }
                ),
                format!("Only {readers} can read these"),
                None,
            ));
        }
        rows
    }
}
