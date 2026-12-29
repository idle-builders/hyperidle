//! Shift.tsx `Graph`, `Parts` and `Node`: what of a task's parts is drawn, in which column, what
//! each chip says and which way the arrows between them go. Drawing them is `design/graph.rs`.
use super::task_page::{Tree, chip_words, waits_for};
use crate::{
    design::{graph::Way, icons::Need as Icon, marks::initials},
    reader::string,
    sidebar_data::{need, paused, task_state},
    sidebar_lists::Paused,
};
use hyperidle_domain::{needs::Need, transitions::TaskState};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

fn id(task: &Value) -> &str {
    string(task, "id").unwrap_or_default()
}

/// Where the graph looks: three levels at most, the one above the picked part, its own, and its
/// parts.
pub struct Focus<'a> {
    /// The task whose parts fill the first column.
    pub from: &'a Value,
    pub columns: usize,
    /// The parts that lead to the picked one.
    path: HashSet<&'a str>,
    /// The task's own parts with parts, while the whole task is shown.
    open: HashSet<&'a str>,
    selected: &'a str,
}

impl<'a> Focus<'a> {
    pub fn new(tree: &Tree<'a>, sel: &'a Value) -> Self {
        let path = tree.path_to(id(sel));
        let whole = std::ptr::eq(sel, tree.root);
        let open: HashSet<&str> = if whole {
            tree.children(tree.root)
                .iter()
                .filter(|k| !tree.children(k).is_empty())
                .map(id)
                .collect()
        } else {
            HashSet::new()
        };
        let depth = if whole { 0 } else { path.len() + 1 };
        let deepest =
            depth + usize::from(!tree.children(sel).is_empty()) + usize::from(!open.is_empty());
        let first = deepest.saturating_sub(2).max(1);
        // The task, the parts to the picked one and the picked one, each a level deeper.
        let mut chain = vec![id(tree.root)];
        chain.extend(&path);
        chain.push(id(sel));
        let from = chain
            .get(first - 1)
            .and_then(|c| tree.get(c))
            .unwrap_or(tree.root);
        Focus {
            from,
            columns: (deepest + 1).saturating_sub(first),
            path: path.into_iter().collect(),
            open,
            selected: id(sel),
        }
    }

    pub fn picked(&self, task: &Value) -> bool {
        self.selected == id(task)
    }

    fn shows_parts(&self, task: &Value) -> bool {
        let id = id(task);
        self.selected == id || self.path.contains(id) || self.open.contains(id)
    }
}

/// What stands in a column: a part with what shows of its own parts, or a long row of finished
/// parts folded into one chip.
pub enum Slot<'a> {
    Part(&'a Value, Vec<Slot<'a>>),
    Folded { parent: &'a str, count: usize },
}

/// The parts under `parent`. More than three finished ones fold, keeping the latest in sight.
pub fn slots<'a>(
    tree: &Tree<'a>,
    parent: &'a Value,
    focus: &Focus<'a>,
    unfolded: &HashSet<String>,
) -> Vec<Slot<'a>> {
    let kids = tree.children(parent);
    let done: Vec<&str> = kids
        .iter()
        .filter(|k| tree.finished(k) && !focus.picked(k) && !focus.path.contains(id(k)))
        .map(id)
        .collect();
    let folded = if done.len() > 3 && !unfolded.contains(id(parent)) {
        &done[..done.len() - 1]
    } else {
        &[]
    };
    kids.iter()
        .filter_map(|k| {
            if folded.contains(&id(k)) {
                return (folded.first() == Some(&id(k))).then(|| Slot::Folded {
                    parent: id(parent),
                    count: folded.len(),
                });
            }
            let below = if focus.shows_parts(k) {
                slots(tree, k, focus, unfolded)
            } else {
                vec![]
            };
            Some(Slot::Part(k, below))
        })
        .collect()
}

/// The parts drawn, each above its own parts, with its column.
pub fn drawn<'a>(slots: &[Slot<'a>]) -> Vec<(&'a Value, usize)> {
    fn walk<'a>(slots: &[Slot<'a>], column: usize, out: &mut Vec<(&'a Value, usize)>) {
        for slot in slots {
            if let Slot::Part(task, below) = slot {
                out.push((task, column));
                walk(below, column + 1, out);
            }
        }
    }
    let mut out = vec![];
    walk(slots, 0, &mut out);
    out
}

#[derive(Debug, PartialEq)]
pub enum Mark {
    Need(Icon),
    Running(String),
    Done,
    Stopped,
    Half,
    Open,
}

/// What a chip says of its part.
pub struct Chip {
    pub mark: Mark,
    /// Has parts of its own.
    pub head: bool,
    pub done: bool,
    /// Leads to the picked part.
    pub path: bool,
    pub words: String,
    /// What is needed further down, and how often.
    pub inside: Vec<(Icon, usize)>,
    /// How many parts it has while they are hidden.
    pub hidden: Option<usize>,
}

/// What the chips say beside the tree: who is on what, and what hangs on each part.
pub struct Said<'a, 'r> {
    pub running: &'r HashSet<&'a str>,
    pub owner: &'r dyn Fn(&Value) -> String,
    /// Shift.tsx `useAround`: the documents, and the open asks with the part they are at.
    pub documents: &'r [Value],
    pub asks: &'r [(String, Value)],
}

/// Shift.tsx `iconOf`: stuck waits on an answer too.
pub fn icon_of(need: Need) -> Icon {
    match need {
        Need::Review => Icon::Review,
        Need::Stuck | Need::Input => Icon::Input,
    }
}

fn plural(n: usize, one: &str, many: &str) -> Option<String> {
    (n > 0).then(|| format!("{n} {}", if n == 1 { one } else { many }))
}

/// What the chips and arrows look up, gathered once for the whole graph.
pub struct Index<'a, 'r> {
    seen: HashSet<&'a str>,
    /// What each drawn part waits for.
    waits: HashMap<*const Value, Vec<String>>,
    /// The parts not drawn that wait for a drawn one.
    before_away: HashMap<String, Vec<&'a Value>>,
    docs: HashMap<&'r str, usize>,
    reviews: HashMap<&'r str, usize>,
}

impl<'a, 'r> Index<'a, 'r> {
    pub fn new(tree: &Tree<'a>, drawn: &[(&'a Value, usize)], said: &Said<'a, 'r>) -> Self {
        let seen: HashSet<&'a str> = drawn.iter().map(|(t, _)| id(t)).collect();
        let mut waits = HashMap::with_capacity(drawn.len());
        for &(task, _) in drawn {
            waits.insert(std::ptr::from_ref(task), waits_for(task));
        }
        let mut before_away: HashMap<String, Vec<&'a Value>> = HashMap::new();
        for &other in tree.tasks() {
            if seen.contains(id(other)) {
                continue;
            }
            for dep in waits_for(other) {
                if !seen.contains(dep.as_str()) {
                    continue;
                }
                let list = before_away.entry(dep).or_default();
                if list.last().is_none_or(|&prev| !std::ptr::eq(prev, other)) {
                    list.push(other);
                }
            }
        }
        let mut docs: HashMap<&'r str, usize> = HashMap::new();
        for doc in said.documents {
            if let Some(parent) = string(doc, "parentId") {
                *docs.entry(parent).or_default() += 1;
            }
        }
        let mut reviews: HashMap<&'r str, usize> = HashMap::new();
        for (at, message) in said.asks {
            if string(message, "type") == Some("review") {
                *reviews.entry(at.as_str()).or_default() += 1;
            }
        }
        Self {
            seen,
            waits,
            before_away,
            docs,
            reviews,
        }
    }

    pub fn chip(
        &self,
        tree: &Tree<'a>,
        task: &'a Value,
        focus: &Focus<'a>,
        said: &Said<'a, '_>,
    ) -> Chip {
        let tid = id(task);
        let done = tree.finished(task);
        let paused = paused(task);
        let stopped = paused == Some(Paused::Stopped) && !done;
        let running = said.running.contains(tid) && paused.is_none() && !done;
        let head = !tree.children(task).is_empty();
        let need = need(task)
            .filter(|_| paused.is_none() && !done && !head)
            .map(icon_of);
        let mark = if let Some(need) = need {
            Mark::Need(need)
        } else if running {
            Mark::Running(initials(&(said.owner)(task)))
        } else if done {
            Mark::Done
        } else if stopped {
            Mark::Stopped
        } else if head || task_state(task) == Some(TaskState::InProgress) {
            Mark::Half
        } else {
            Mark::Open
        };
        let documents = self.docs.get(tid).copied().unwrap_or(0);
        let reviews = self.reviews.get(tid).copied().unwrap_or(0);
        let mut words = chip_words(tree, task, said.running, said.owner);
        for extra in [
            plural(documents, "doc", "docs"),
            plural(reviews, "review", "reviews"),
        ]
        .into_iter()
        .flatten()
        {
            words = format!("{words} · {extra}");
        }
        let inside = if head && paused.is_none() {
            [(Need::Input, Icon::Input), (Need::Review, Icon::Review)]
                .into_iter()
                .map(|(need, icon)| (icon, tree.needs_below(task, need)))
                .filter(|(_, count)| *count > 0)
                .collect()
        } else {
            vec![]
        };
        Chip {
            mark,
            head,
            done,
            path: focus.path.contains(tid),
            words,
            inside,
            hidden: (head && !focus.shows_parts(task)).then(|| tree.children(task).len()),
        }
    }

    /// A line for each wait of `task` whose other end is not drawn.
    pub fn away(&self, tree: &Tree<'a>, task: &'a Value) -> Vec<String> {
        fn title(task: Option<&Value>) -> &str {
            task.and_then(|t| string(t, "title")).unwrap_or_default()
        }
        let after = self
            .waits
            .get(&std::ptr::from_ref(task))
            .map(Vec::as_slice)
            .unwrap_or_default()
            .iter()
            .filter(|d| !self.seen.contains(d.as_str()))
            .map(|d| format!("after {}", title(tree.get(d))));
        let before = self
            .before_away
            .get(id(task))
            .map(Vec::as_slice)
            .unwrap_or_default()
            .iter()
            .map(|o| format!("{} comes after", title(Some(o))));
        after.chain(before).collect()
    }

    /// The arrows between drawn parts: from the part waited for, to the one that waits, which way,
    /// and whether the wait is still on.
    pub fn arrows(
        &self,
        tree: &Tree<'a>,
        drawn: &[(&'a Value, usize)],
    ) -> Vec<(&'a str, &'a str, Way, bool)> {
        let place: HashMap<&str, usize> = drawn
            .iter()
            .enumerate()
            .map(|(at, (t, _))| (id(t), at))
            .collect();
        let mut out = vec![];
        for (to_at, &(to, to_column)) in drawn.iter().enumerate() {
            let deps = self
                .waits
                .get(&std::ptr::from_ref(to))
                .map(Vec::as_slice)
                .unwrap_or_default();
            for dep in deps {
                let Some(&from_at) = place.get(dep.as_str()) else {
                    continue;
                };
                let (from, column) = drawn[from_at];
                let way = if column == to_column {
                    // The chips of one column stand in the order they are drawn.
                    let between = drawn.get(from_at + 1..to_at);
                    if between.is_some_and(|d| d.iter().any(|(_, c)| *c == column)) {
                        Way::Out
                    } else {
                        Way::Down
                    }
                } else if column > to_column {
                    Way::Left
                } else {
                    Way::Right
                };
                out.push((id(from), id(to), way, !tree.finished(from)));
            }
        }
        out
    }
}

#[cfg(test)]
#[path = "graph_tests.rs"]
mod tests;
