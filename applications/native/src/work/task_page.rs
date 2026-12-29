//! task-page.ts: where a task and its parts stand, in words, from what `open_task` returns. A need
//! is a person's input or review, a pause is the person who paused it, and a parent counts its
//! finished parts.
use crate::{
    design::marks::Sender,
    local::json,
    reader::{parse_iso_ms, string},
    sidebar_data::{need, paused, task_state},
    sidebar_lists::{need_words, pause_words, short_name},
};
use hyperidle_domain::{needs::Need, transitions::TaskState};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

pub type People<'a> = HashMap<&'a str, Sender<'a>>;

/// What the ends of the tree below a task add up to, counted once for every task.
#[derive(Clone, Copy, Default)]
struct Stats {
    leaves: usize,
    done: usize,
    input: usize,
    review: usize,
    stuck: usize,
}

/// A task of the tree by its id. The root's parts come beside it, every other task holds its own.
pub struct Tree<'a> {
    pub root: &'a Value,
    parts: &'a [Value],
    /// Root first, each task before its parts.
    order: Vec<&'a Value>,
    by_id: HashMap<&'a str, &'a Value>,
    parent_of: HashMap<&'a str, &'a str>,
    stats: HashMap<*const Value, Stats>,
}

fn id(task: &Value) -> &str {
    string(task, "id").unwrap_or_default()
}

fn list<'a>(value: &'a Value, field: &str) -> &'a [Value] {
    value
        .get(field)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}

impl<'a> Tree<'a> {
    /// `open_task`'s `task` and `children`.
    pub fn new(root: &'a Value, parts: &'a [Value]) -> Self {
        let mut tree = Self {
            root,
            parts,
            order: vec![],
            by_id: HashMap::new(),
            parent_of: HashMap::new(),
            stats: HashMap::new(),
        };
        tree.walk(root, parts);
        tree
    }

    fn walk(&mut self, task: &'a Value, parts: &'a [Value]) -> Stats {
        self.order.push(task);
        self.by_id.insert(id(task), task);
        let stats = if parts.is_empty() {
            let n = need(task);
            Stats {
                leaves: 1,
                done: usize::from(task_state(task) == Some(TaskState::Done)),
                input: usize::from(n == Some(Need::Input)),
                review: usize::from(n == Some(Need::Review)),
                stuck: usize::from(n == Some(Need::Stuck)),
            }
        } else {
            let mut sum = Stats::default();
            for part in parts {
                self.parent_of.insert(id(part), id(task));
                let s = self.walk(part, list(part, "children"));
                sum.leaves += s.leaves;
                sum.done += s.done;
                sum.input += s.input;
                sum.review += s.review;
                sum.stuck += s.stuck;
            }
            sum
        };
        self.stats.insert(std::ptr::from_ref(task), stats);
        stats
    }

    pub fn tasks(&self) -> &[&'a Value] {
        &self.order
    }

    pub fn get(&self, id_: &str) -> Option<&'a Value> {
        self.by_id.get(id_).copied()
    }

    /// The part in the address if the task has it, else the root.
    pub fn selected(&self, part: Option<&str>) -> &'a Value {
        part.and_then(|p| self.get(p)).unwrap_or(self.root)
    }

    pub fn children(&self, task: &'a Value) -> &'a [Value] {
        if std::ptr::eq(task, self.root) {
            self.parts
        } else {
            list(task, "children")
        }
    }

    /// The parts that lead from the root down to this one, nearest last. Neither end is included.
    pub fn path_to(&self, id_: &str) -> Vec<&'a str> {
        let mut path = vec![];
        let mut at = self.parent_of.get(id_).copied();
        while let Some(here) = at {
            at = self.parent_of.get(here).copied();
            if at.is_some() {
                path.push(here);
            }
        }
        path.reverse();
        path
    }

    fn visit_leaves(&self, task: &'a Value, f: &mut impl FnMut(&'a Value)) {
        let parts = self.children(task);
        if parts.is_empty() {
            f(task);
        } else {
            for part in parts {
                self.visit_leaves(part, f);
            }
        }
    }

    pub fn finished(&self, task: &'a Value) -> bool {
        let s = self.stats(task);
        s.done == s.leaves
    }

    /// How many parts at the ends of the tree below need it; a parent counts them.
    pub fn needs_below(&self, task: &'a Value, kind: Need) -> usize {
        if self.children(task).is_empty() {
            return 0;
        }
        let s = self.stats(task);
        match kind {
            Need::Input => s.input,
            Need::Review => s.review,
            Need::Stuck => s.stuck,
        }
    }

    fn stats(&self, task: &'a Value) -> Stats {
        self.stats
            .get(&std::ptr::from_ref(task))
            .copied()
            .unwrap_or_default()
    }

    fn counts(&self, task: &'a Value, running: &HashSet<&str>) -> Counts {
        let has_children = !self.children(task).is_empty();
        let s = self.stats(task);
        let mut active = 0;
        if !running.is_empty() {
            self.visit_leaves(task, &mut |l| {
                if running.contains(id(l)) {
                    active += 1;
                }
            });
        }
        Counts {
            done: s.done,
            all: s.leaves,
            input: if has_children { s.input } else { 0 },
            review: if has_children { s.review } else { 0 },
            running: active,
        }
    }
}

struct Counts {
    done: usize,
    all: usize,
    input: usize,
    review: usize,
    running: usize,
}

/// Start assigns the run before the runner opens its session.
pub fn running_task_ids<'a>(
    tree: &Tree<'a>,
    sessions: &[Value],
    has_run_owner: impl Fn(&str) -> bool,
) -> HashSet<&'a str> {
    let asked: HashSet<&str> = sessions
        .iter()
        .filter_map(|s| string(s, "taskId").filter(|id| !id.is_empty()))
        .collect();
    tree.tasks()
        .iter()
        .filter(|t| {
            let tid = id(t);
            (!tid.is_empty() && asked.contains(tid))
                || (task_state(t) == Some(TaskState::Accepted)
                    && paused(t).is_none()
                    && need(t).is_none()
                    && string(t, "ownerAgentId")
                        .filter(|o| !o.is_empty())
                        .is_some_and(&has_run_owner))
        })
        .map(|t| id(t))
        .collect()
}

/// The parts this one waits for.
pub fn waits_for(task: &Value) -> Vec<String> {
    let Some(parsed) = string(task, "dependencies").and_then(json) else {
        return vec![];
    };
    parsed
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect()
}

const NUMBER_WORDS: [&str; 13] = [
    "no", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven",
    "twelve",
];

fn say(n: usize) -> String {
    NUMBER_WORDS
        .get(n)
        .map_or_else(|| n.to_string(), |w| (*w).into())
}

fn upper(s: &str) -> String {
    let mut letters = s.chars();
    letters
        .next()
        .map_or_else(String::new, |c| c.to_uppercase().chain(letters).collect())
}

/// "12 min ago", "6h ago", "yesterday", "9 days ago", "2 weeks ago".
pub fn ago(iso: &str, now_ms: i64) -> String {
    let round = |n: i64, by: i64| (n + by / 2).div_euclid(by);
    let Some(at) = parse_iso_ms(iso) else {
        return "NaN weeks ago".into();
    };
    let since = now_ms - at;
    let minutes = round(since, 60_000).max(1);
    if minutes < 60 {
        return format!("{minutes} min ago");
    }
    let hours = round(minutes, 60);
    if hours < 24 {
        return format!("{hours}h ago");
    }
    match round(hours, 24) {
        1 => "yesterday".into(),
        days if days < 14 => format!("{days} days ago"),
        days => format!("{} weeks ago", round(days, 7)),
    }
}

/// "6 of 12 done · 1 needs input · 1 needs review · 1 running"; a stopped task says only that.
pub fn tally<'a>(tree: &Tree<'a>, task: &'a Value, running: &HashSet<&str>) -> String {
    let c = tree.counts(task, running);
    let head = format!("{} of {} done", c.done, c.all);
    if paused(task) == Some(crate::sidebar_lists::Paused::Stopped) {
        return format!("{head} · stopped");
    }
    let mut said = vec![head];
    if paused(task).is_some() {
        said.push("on hold".into());
    }
    for (n, words) in [
        (c.input, "needs input"),
        (c.review, "needs review"),
        (c.running, "running"),
    ] {
        if n > 0 {
            said.push(format!("{n} {words}"));
        }
    }
    said.join(" · ")
}

fn state_words(state: TaskState) -> &'static str {
    match state {
        TaskState::Proposed | TaskState::Accepted => "Not started",
        TaskState::Hold => "Waits",
        TaskState::InProgress => "Under way",
        TaskState::Blocked => "Stuck",
        TaskState::Review => "Needs review",
        TaskState::Done => "Done",
        TaskState::Killed => "Called off",
    }
}

/// The few words under a part's name.
pub fn chip_words<'a>(
    tree: &Tree<'a>,
    task: &'a Value,
    running: &HashSet<&str>,
    owner: &dyn Fn(&Value) -> String,
) -> String {
    if tree.finished(task) {
        return "Done".into();
    }
    if let Some(paused) = paused(task) {
        return pause_words(paused).into();
    }
    if !tree.children(task).is_empty() {
        let c = tree.counts(task, running);
        return format!("{} of {} done", c.done, c.all);
    }
    if let Some(need) = need(task) {
        return need_words(need).into();
    }
    if running.contains(id(task)) && task_state(task) != Some(TaskState::Killed) {
        let name = string(task, "ownerAgentId")
            .filter(|o| !o.is_empty())
            .map_or_else(String::new, |_| owner(task));
        return if name.is_empty() {
            "Under way".into()
        } else {
            format!("{name} is on it")
        };
    }
    task_state(task).map_or("", state_words).into()
}

/// The task's state in the bar above the page.
pub fn head_words<'a>(
    tree: &Tree<'a>,
    task: &'a Value,
    running: &HashSet<&str>,
    owner: &dyn Fn(&Value) -> String,
) -> String {
    if let Some(paused) = paused(task)
        && !tree.finished(task)
    {
        return pause_words(paused).into();
    }
    if !tree.children(task).is_empty() {
        let c = tree.counts(task, running);
        return if c.done == c.all {
            "Done".into()
        } else {
            format!("{} of {} done", c.done, c.all)
        };
    }
    chip_words(tree, task, running, owner)
}

pub fn closing(task: &Value) -> &'static str {
    if list(task, "doneWhen")
        .iter()
        .any(|l| string(l, "by") == Some("review"))
    {
        "Was reviewed before it closed"
    } else {
        "Closed by itself"
    }
}

/// When a finished task was finished.
pub fn finished_at(task: &Value) -> &str {
    string(task, "completedAt")
        .or_else(|| string(task, "updatedAt"))
        .unwrap_or_default()
}

/// One sentence or two on where a task stands, under its title.
pub fn stand_line<'a>(
    tree: &Tree<'a>,
    task: &'a Value,
    running: &HashSet<&str>,
    owner: &dyn Fn(&Value) -> String,
    now_ms: i64,
) -> String {
    use crate::sidebar_lists::Paused;
    let done = tree.finished(task);
    match paused(task) {
        Some(Paused::Stopped) if !done => {
            return "Stopped. The agents stopped where they were; nothing they did is undone. Start again, and they pick up from there.".into();
        }
        Some(Paused::Hold) if !done => {
            return "On hold. The agents finish what they are doing, then wait.".into();
        }
        _ => {}
    }
    let state = task_state(task);
    if state == Some(TaskState::Killed) {
        return "Called off. It will not run again.".into();
    }
    let when = ago(finished_at(task), now_ms);
    if !tree.children(task).is_empty() {
        let c = tree.counts(task, running);
        if done {
            let all = if c.all == 2 {
                "Both parts are".into()
            } else {
                format!("All {} parts are", say(c.all))
            };
            return format!("Done {when}. {all} finished.");
        }
        let rest: Vec<String> = [
            (c.input, "needs input", "need input"),
            (c.review, "needs a review", "need a review"),
            (c.running, "is running", "are running"),
        ]
        .into_iter()
        .filter(|(n, ..)| *n > 0)
        .map(|(n, one, many)| format!("{} {}", say(n), if n == 1 { one } else { many }))
        .collect();
        // Past twelve, words read worse than digits; one line never mixes the two.
        let of = if c.all > 12 {
            format!("{} of {}", c.done, c.all)
        } else {
            format!("{} of {}", upper(&say(c.done)), say(c.all))
        };
        let parts = format!("{of} parts are done.");
        return if rest.is_empty() {
            parts
        } else {
            format!("{parts} {}.", upper(&rest.join(", ")))
        };
    }
    if done {
        let how = if closing(task) == "Closed by itself" {
            "closed by itself"
        } else {
            "was reviewed before it closed"
        };
        return format!("Done {when}. It {how}.");
    }
    match need(task) {
        Some(Need::Stuck) => {
            return format!("{} is stuck, and waits for an answer.", owner(task));
        }
        Some(Need::Input) => {
            return format!(
                "{} stopped to ask a question, and waits for the answer.",
                owner(task)
            );
        }
        Some(Need::Review) => {
            return "The work is finished. It closes once it is reviewed.".into();
        }
        None => {}
    }
    if running.contains(id(task)) {
        return format!("{} is working on this.", owner(task));
    }
    let after: Vec<String> = waits_for(task)
        .iter()
        .filter_map(|id| tree.get(id))
        .filter(|d| !tree.finished(d))
        .map(|d| format!("“{}”", string(d, "title").unwrap_or_default()))
        .collect();
    let after = after.join(" and ");
    if state == Some(TaskState::Hold) && !after.is_empty() {
        return format!("Waits for {after}. It starts by itself when that is done.");
    }
    if state == Some(TaskState::InProgress) {
        return format!("{} is on this. Nothing is running right now.", owner(task));
    }
    if after.is_empty() {
        "Not started.".into()
    } else {
        format!("Not started. It comes after {after}.")
    }
}

/// A run as the task page shows it: who ran, how it went, and when it ended or started.
#[derive(Debug, PartialEq)]
pub struct Run<'a> {
    pub id: &'a str,
    pub name: &'a str,
    /// `running`, `queued` or `ended`.
    pub state: &'a str,
    pub notes: Option<&'a str>,
    pub failure: Option<&'a str>,
    pub when: Option<&'a str>,
}

/// A task's runs from its sessions, newest first.
pub fn runs_of<'a>(
    sessions: impl IntoIterator<Item = &'a Value>,
    people: &People<'a>,
) -> Vec<Run<'a>> {
    let when = |s: &'a Value| {
        ["endedAt", "startedAt", "queuedAt"]
            .into_iter()
            .find_map(|field| string(s, field))
    };
    let mut newest: Vec<&Value> = sessions.into_iter().collect();
    newest.sort_by_key(|s| std::cmp::Reverse(when(s).and_then(parse_iso_ms).unwrap_or(0)));
    newest
        .into_iter()
        .map(|s| {
            let agent = string(s, "agentId").unwrap_or_default();
            Run {
                id: id(s),
                name: people.get(agent).map_or(agent, |p| p.name),
                state: string(s, "state").unwrap_or_default(),
                notes: string(s, "handoverNotes"),
                failure: string(s, "failureReason")
                    .filter(|_| string(s, "outcome") == Some("failed")),
                when: when(s),
            }
        })
        .collect()
}

/// A run's full name or a person's first name. Without an owner, whoever's run did the work:
/// tasks worked on from the inbox are never given one.
pub fn owner_name(task: &Value, people: &People<'_>, runs: &[Run<'_>]) -> String {
    if let Some(owner) = string(task, "ownerAgentId").filter(|o| !o.is_empty()) {
        return people
            .get(owner)
            .map_or_else(String::new, |p| short_name(p.name, p.run).into());
    }
    runs.iter()
        .find(|r| r.state == "running" || r.state == "ended")
        .map_or_else(|| "Nobody".into(), |r| r.name.into())
}

/// A task handed off in a conversation that was there before it links back to it.
pub fn came_from(task: &Value, thread: &Value) -> bool {
    let made = |v| string(v, "createdAt").and_then(parse_iso_ms);
    matches!((made(thread), made(task)), (Some(thread), Some(task)) if thread < task)
}

/// Parts share their task's conversation, so one open question or review is found from each of
/// them. Each shows once: at the part it names, or else at the first task it was found at. An ask
/// is the task it was found at and its message.
pub fn one_per_ask<'a>(asks: &[(&'a str, &'a Value)]) -> Vec<(&'a str, &'a Value)> {
    let named = |message: &'a Value| string(message.get("payload")?, "taskId");
    let mut kept: Vec<(&str, &Value)> = vec![];
    for &(task, message) in asks {
        match kept.iter_mut().find(|(_, m)| id(m) == id(message)) {
            None => kept.push((task, message)),
            Some(held) => {
                if named(message) == Some(task) && named(held.1) != Some(held.0) {
                    *held = (task, message);
                }
            }
        }
    }
    kept
}

#[cfg(test)]
#[path = "task_page_tests.rs"]
mod tests;
