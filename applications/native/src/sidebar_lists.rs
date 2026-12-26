//! The rules of the sidebar's lists: which rows, in what order, with what words, marks and ages.
//! No drawing, network or clock: the time and the Mac's time zone are passed in. How a thread shows
//! its senders is in `design::marks`.
//!
//! Each list is in priority order: what you owe first, then what is new to you, then the rest. "New
//! to you" is an unread notification about the thing.
use crate::reader::{parse_iso_ms, string};
use hyperidle_domain::{needs::Need, transitions::TaskState};
use icu_collator::{Collator, CollatorBorrowed};
use rune_json::Value;
use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet, hash_map::Entry},
    sync::LazyLock,
};

pub const SYSTEM_ACTOR_ID: &str = "system:propagation";
pub const SYSTEM_ACTOR_NAME: &str = "HyperIdle";

/// A status drawn as a mark instead of its word; the word stays on hover.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Input,
    Review,
    Mention,
    Queued,
    Run,
    Done,
    Stopped,
}

/// A person paused it: the agents finish and wait, or stopped where they were.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Paused {
    Hold,
    Stopped,
}

/// One row of a list.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Item {
    pub id: String,
    pub title: String,
    /// The status in words.
    pub state: String,
    pub mark: Option<Mark>,
    pub who: String,
    pub age: String,
    /// You owe something: bold, listed first.
    pub yours: bool,
    /// Something new you have not seen.
    pub fresh: bool,
    /// The team a task belongs to, so Work can be narrowed to one.
    pub team: Option<String>,
    pub archived: bool,
    /// Pinned to the top of Conversations in My order.
    pub pinned: bool,
    /// Can be archived right from the sidebar row.
    pub can_archive: bool,
    /// Custom order of pinned conversations and of tasks.
    pub position: i64,
    /// When it last moved, for recency in My order.
    pub at: String,
}

/// The time now, and how far the local clock is from UTC (in seconds) at a given instant (in ms).
#[derive(Clone, Copy)]
pub struct Clock<'a> {
    pub now_ms: i64,
    pub utc_offset_secs: &'a dyn Fn(i64) -> i64,
}

#[derive(Clone, Copy, Default)]
pub struct ThreadRow<'a> {
    pub id: &'a str,
    pub title: &'a str,
    pub last_active_at: &'a str,
    pub last_sender_id: Option<&'a str>,
    pub last_message_preview: Option<&'a str>,
    pub mentions_you: bool,
    pub need: Option<Need>,
    pub pinned: bool,
    pub position: i64,
    pub resolved: bool,
}

#[derive(Clone, Copy)]
pub struct TaskRow<'a> {
    pub id: &'a str,
    pub parent_id: Option<&'a str>,
    pub team_id: &'a str,
    pub owner_id: Option<&'a str>,
    pub title: &'a str,
    pub state: TaskState,
    pub need: Option<Need>,
    pub paused: Option<Paused>,
    pub updated_at: &'a str,
    pub archived: bool,
    pub position: i64,
}

#[derive(Clone, Copy, Default)]
pub struct DocRow<'a> {
    pub id: &'a str,
    pub title: &'a str,
    pub proposed: bool,
    pub html: bool,
    pub updated_by: &'a str,
    pub updated_at: &'a str,
    pub scope_id: Option<&'a str>,
    pub parent_kind: Option<&'a str>,
    pub parent_id: Option<&'a str>,
    pub position: i64,
    pub icon: Option<&'a str>,
}

/// What a notification is about.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "the bell's list draws this, in package 3.8")
)]
#[derive(Clone, Copy, Default)]
pub struct Change<'a> {
    /// "task", "thread", "document" or "user".
    pub object: &'a str,
    pub object_id: &'a str,
    pub kind: &'a str,
    pub actor: &'a str,
    pub at: &'a str,
    /// `after.state`, `after.status` and `after.type`.
    pub state: Option<&'a str>,
    pub status: Option<&'a str>,
    pub message_type: Option<&'a str>,
    /// `after.payload.refs`: what the message names.
    pub refs: Option<&'a Value>,
}

/// An inbox row as the server sends it.
#[derive(Clone, Copy)]
pub struct InboxRow<'a> {
    pub id: &'a str,
    pub read: bool,
    pub change: Option<Change<'a>>,
}

#[derive(Clone, Copy)]
pub struct Notification<'a> {
    pub id: &'a str,
    pub read: bool,
    pub change: Change<'a>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Team {
    pub id: String,
    pub name: String,
}

/// A node of the knowledge tree; a team's space sits at the top of it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Doc {
    pub id: String,
    pub title: String,
    /// The team whose space it is in.
    pub team: String,
    pub icon: Option<String>,
    pub note: Option<&'static str>,
    pub children: Vec<Doc>,
    pub space: bool,
}

pub type Names = HashMap<String, String>;

/// `localeCompare`, as the browser orders names and titles.
fn compare_words(a: &str, b: &str) -> Ordering {
    static COLLATOR: LazyLock<Option<CollatorBorrowed<'static>>> =
        LazyLock::new(|| Collator::try_new(Default::default(), Default::default()).ok());
    COLLATOR
        .as_ref()
        .map_or_else(|| a.cmp(b), |c| c.compare(a, b))
}

/// Pairs by key, as a JavaScript `Map` keeps them: in the order first seen, with the last value.
fn latest<'a, V>(pairs: impl IntoIterator<Item = (&'a str, V)>) -> Vec<(&'a str, V)> {
    let mut at: HashMap<&str, usize> = HashMap::new();
    let mut out: Vec<(&str, V)> = Vec::new();
    for (key, value) in pairs {
        match at.entry(key) {
            Entry::Occupied(seen) => out[*seen.get()].1 = value,
            Entry::Vacant(new) => {
                new.insert(out.len());
                out.push((key, value));
            }
        }
    }
    out
}

/// Unread notifications, by the id of what they are about.
fn unread_about<'a>(inbox: &[Notification<'a>], object: &str) -> Vec<(&'a str, Change<'a>)> {
    latest(
        inbox
            .iter()
            .filter(|n| !n.read && n.change.object == object)
            .map(|n| (n.change.object_id, n.change)),
    )
}

/// The rows a window shows: every one of a person's rows is about a change.
pub fn notifications_of<'a>(rows: &[InboxRow<'a>]) -> Vec<Notification<'a>> {
    rows.iter()
        .filter_map(|r| {
            r.change.map(|change| Notification {
                id: r.id,
                read: r.read,
                change,
            })
        })
        .collect()
}

/// Open rows and the archived ones below them.
pub fn split_inbox(items: &[Item]) -> (Vec<&Item>, Vec<&Item>) {
    items.iter().partition(|i| !i.archived)
}

fn newest_first(a: &Item, b: &Item) -> Ordering {
    b.at.cmp(&a.at)
}

fn by_position(a: &&Item, b: &&Item) -> Ordering {
    a.position.cmp(&b.position).then_with(|| newest_first(a, b))
}

/// Conversations in My order: pinned on top by position, then the others by recency.
pub fn conversations_by_order(items: &[Item]) -> (Vec<&Item>, Vec<&Item>) {
    let (mut pinned, mut rest): (Vec<_>, Vec<_>) = items.iter().partition(|i| i.pinned);
    pinned.sort_by(by_position);
    rest.sort_by(|a, b| newest_first(a, b));
    (pinned, rest)
}

/// Work in My order: open tasks by position, then the archived by recency.
pub fn work_by_order(items: &[Item]) -> Vec<&Item> {
    let (mut open, mut archived) = split_inbox(items);
    open.sort_by(by_position);
    archived.sort_by(|a, b| newest_first(a, b));
    open.append(&mut archived);
    open
}

/// The positions to write after dragging `from` onto `to` among `rows` of (id, position). Rows
/// keep the slots on screen, so hidden teams keep their gaps, and ties are broken on the way.
pub fn position_changes(rows: &[(&str, i64)], from: &str, to: &str) -> Vec<(String, i64)> {
    let ids: Vec<&str> = rows.iter().map(|r| r.0).collect();
    let old: HashMap<&str, i64> = rows.iter().copied().collect();
    let mut previous = -1;
    reorder_ids(&ids, from, to)
        .into_iter()
        .zip(rows)
        .filter_map(|(id, &(_, slot))| {
            previous = slot.max(previous + 1);
            (old.get(&id) != Some(&previous)).then(|| (id.to_owned(), previous))
        })
        .collect()
}

/// Moves `from` to the slot of `to`.
pub fn reorder_ids<'a>(ids: &[&'a str], from: &str, to: &str) -> Vec<&'a str> {
    let mut next = ids.to_vec();
    let slot = |id| ids.iter().position(|&other| other == id);
    if let (Some(from), Some(to)) = (slot(from), slot(to)) {
        let moved = next.remove(from);
        next.insert(to, moved);
    }
    next
}

/// "1 task", "6 tasks".
pub fn count_tasks(n: usize) -> String {
    format!("{n} {}", if n == 1 { "task" } else { "tasks" })
}

const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;
const WEEKDAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sept", "Oct", "Nov", "Dec",
];

/// How long ago, the way a list row says it: now, 12m, 8h, yesterday, Mon, 3 Sept. Empty for a
/// time that does not read.
pub fn age(at: &str, clock: Clock) -> String {
    let Some(at) = parse_iso_ms(at) else {
        return String::new();
    };
    let ms = clock.now_ms - at;
    if ms < MINUTE {
        "now".into()
    } else if ms < HOUR {
        format!("{}m", ms / MINUTE)
    } else if ms < DAY {
        format!("{}h", ms / HOUR)
    } else if ms < 2 * DAY {
        "yesterday".into()
    } else {
        let days = (at + (clock.utc_offset_secs)(at) * 1000).div_euclid(DAY);
        if ms < 7 * DAY {
            // 1 January 1970 was a Thursday.
            WEEKDAYS[(days + 4).rem_euclid(7) as usize].into()
        } else {
            let (month, day) = month_and_day(days);
            format!("{day} {}", MONTHS[month])
        }
    }
}

/// The month, from 0, and the day of the month of a count of days since 1970.
fn month_and_day(days: i64) -> (usize, i64) {
    // Counted from 1 March of year 0, so the leap day ends its year.
    let day = (days + 719_468).rem_euclid(146_097);
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let in_year = day - (365 * year + year / 4 - year / 100);
    let from_march = (5 * in_year + 2) / 153;
    let month = (from_march + 2) % 12;
    (month as usize, in_year - (153 * from_march + 2) / 5 + 1)
}

/// The program as a run's name spells it: "claude" is "Claude", as in "Claude for Finn".
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "packages 3.5 to 3.8 name runs with this")
)]
pub fn program_name(program: &str) -> String {
    let mut letters = program.chars();
    letters.next().map_or_else(String::new, |first| {
        first.to_uppercase().collect::<String>() + &letters.as_str().to_lowercase()
    })
}

/// A run's full name identifies the program and the person it works for; a person goes by the
/// first name.
pub fn short_name(name: &str, run: bool) -> &str {
    match name.split_once(' ') {
        Some((first, _)) if !run => first,
        _ => name,
    }
}

/// `users` are (id, name, is a run).
pub fn names_of<'a>(users: impl IntoIterator<Item = (&'a str, &'a str, bool)>) -> Names {
    // The system sender is hidden from the user list, yet its notices are read in threads.
    std::iter::once((SYSTEM_ACTOR_ID, SYSTEM_ACTOR_NAME))
        .chain(
            users
                .into_iter()
                .map(|(id, name, run)| (id, short_name(name, run))),
        )
        .map(|(id, name)| (id.to_owned(), name.to_owned()))
        .collect()
}

/// Every team anyone is in, from their (id, name) memberships, sorted by name.
pub fn teams_of<'a>(memberships: impl IntoIterator<Item = (&'a str, &'a str)>) -> Vec<Team> {
    let mut teams: Vec<Team> = latest(memberships)
        .into_iter()
        .map(|(id, name)| Team {
            id: id.into(),
            name: name.into(),
        })
        .collect();
    teams.sort_by(|a, b| compare_words(&a.name, &b.name));
    teams
}

pub fn need_words(need: Need) -> &'static str {
    match need {
        Need::Stuck => "Stuck",
        Need::Input => "Needs input",
        Need::Review => "Needs review",
    }
}

pub fn pause_words(paused: Paused) -> &'static str {
    match paused {
        Paused::Hold => "On hold",
        Paused::Stopped => "Stopped",
    }
}

pub fn state_words(state: TaskState) -> &'static str {
    match state {
        TaskState::Proposed | TaskState::Accepted => "Queued",
        TaskState::InProgress => "Under way",
        TaskState::Blocked => "Stuck",
        TaskState::Review => "Needs review",
        TaskState::Hold => "Waits",
        TaskState::Done => "Done",
        TaskState::Killed => "Stopped",
    }
}

fn name_of<'a>(names: &'a Names, id: &str) -> &'a str {
    names.get(id).map_or("", String::as_str)
}

pub fn conversation_items(
    threads: &[ThreadRow],
    you: &str,
    names: &Names,
    inbox: &[Notification],
    clock: Clock,
) -> Vec<Item> {
    let unread: HashMap<&str, Change> = inbox
        .iter()
        .filter(|n| !n.read && n.change.object == "thread")
        .map(|n| (n.change.object_id, n.change))
        .collect();
    let mut items: Vec<Item> = threads
        .iter()
        .map(|t| {
            let last = if t.last_sender_id == Some(you) {
                "You"
            } else {
                name_of(names, t.last_sender_id.unwrap_or(""))
            };
            let mut item = Item {
                id: t.id.into(),
                title: t.title.into(),
                age: age(t.last_active_at, clock),
                pinned: t.pinned,
                position: t.position,
                at: t.last_active_at.into(),
                ..Item::default()
            };
            // A mention waits on you until you have read what you were told about it.
            if t.mentions_you && unread.contains_key(t.id) {
                item.state = "Mentioned you".into();
                item.mark = Some(Mark::Mention);
                item.who = last.into();
                item.yours = true;
            } else if let Some(need) = t.need {
                item.state = need_words(need).into();
                item.mark = Some(if need == Need::Review {
                    Mark::Review
                } else {
                    Mark::Input
                });
                item.who = if need == Need::Review {
                    last.into()
                } else {
                    format!("{last} asks")
                };
                item.yours = true;
            } else if let Some(reply) = unread.get(t.id) {
                item.state = "New reply".into();
                item.who = name_of(names, reply.actor).into();
                item.fresh = true;
                item.can_archive = true;
            } else {
                if !last.is_empty() {
                    item.state = format!("{last}:");
                }
                item.who = t.last_message_preview.unwrap_or("").into();
                item.archived = t.resolved;
                item.can_archive = !t.resolved;
            }
            item
        })
        .collect();
    items.sort_by_key(|i| match (i.yours, i.fresh) {
        (true, _) => 0,
        (_, true) => 1,
        _ => 2,
    });
    items
}

/// A need wins the mark unless the task is paused, and stuck shares the question mark. A state
/// alone never draws a need mark; the server already turns a blocked task into "stuck".
fn mark_of(t: &TaskRow) -> Mark {
    match (t.paused, t.need) {
        (Some(Paused::Stopped), _) => Mark::Stopped,
        (None, Some(Need::Review)) => Mark::Review,
        (None, Some(_)) => Mark::Input,
        _ => match t.state {
            TaskState::Proposed | TaskState::Accepted | TaskState::Hold => Mark::Queued,
            TaskState::InProgress | TaskState::Blocked | TaskState::Review => Mark::Run,
            TaskState::Done => Mark::Done,
            TaskState::Killed => Mark::Stopped,
        },
    }
}

/// Every task without parts of its own below `task`, or the task itself.
fn leaves<'a>(
    task: &'a TaskRow<'a>,
    kids: &HashMap<&str, Vec<&'a TaskRow<'a>>>,
) -> Vec<&'a TaskRow<'a>> {
    match kids.get(task.id) {
        Some(under) => under.iter().flat_map(|t| leaves(t, kids)).collect(),
        None => vec![task],
    }
}

/// Root tasks only: the agent owns them, so nothing here is yours; the review is in Conversations.
pub fn work_items(
    tasks: &[TaskRow],
    names: &Names,
    inbox: &[Notification],
    clock: Clock,
) -> Vec<Item> {
    let mut kids: HashMap<&str, Vec<&TaskRow>> = HashMap::new();
    for t in tasks {
        if let Some(parent) = t.parent_id.filter(|p| !p.is_empty()) {
            kids.entry(parent).or_default().push(t);
        }
    }
    let unread: HashSet<&str> = inbox
        .iter()
        .filter(|n| !n.read && n.change.object == "task")
        .map(|n| n.change.object_id)
        .collect();
    let mut items: Vec<Item> = tasks
        .iter()
        .filter(|t| t.parent_id.is_none() && t.state != TaskState::Killed)
        .map(|t| {
            let parts = if kids.contains_key(t.id) {
                leaves(t, &kids)
            } else {
                Vec::new()
            };
            let done = parts.iter().filter(|p| p.state == TaskState::Done).count();
            let state = if let Some(paused) = t.paused {
                pause_words(paused).into()
            } else if let Some(need) = t.need {
                need_words(need).into()
            } else if !parts.is_empty() && t.state != TaskState::Done {
                format!("{done} of {} done", parts.len())
            } else {
                state_words(t.state).into()
            };
            Item {
                id: t.id.into(),
                title: t.title.into(),
                state,
                mark: Some(mark_of(t)),
                who: name_of(names, t.owner_id.unwrap_or("")).into(),
                age: age(t.updated_at, clock),
                fresh: unread.contains(t.id),
                team: Some(t.team_id.into()),
                archived: t.archived,
                can_archive: t.state == TaskState::Done && !t.archived,
                position: t.position,
                at: t.updated_at.into(),
                ..Item::default()
            }
        })
        .collect();
    let needs = [Need::Stuck, Need::Input, Need::Review].map(need_words);
    items.sort_by_key(|i| {
        if i.fresh {
            0
        } else if needs.contains(&i.state.as_str()) {
            1
        } else if i.state == "Done" {
            3
        } else {
            2
        }
    });
    items
}

/// Drafts someone else wrote wait for you to publish them; then what changed since you looked.
pub fn knowledge_items(
    docs: &[DocRow],
    you: &str,
    names: &Names,
    teams: &[Team],
    inbox: &[Notification],
    clock: Clock,
) -> Vec<Item> {
    let who = |id| names.get(id).map_or("someone", String::as_str);
    let mut drafts = HashSet::new();
    let mut items: Vec<Item> = docs
        .iter()
        .filter(|d| d.proposed && d.updated_by != you)
        .map(|d| {
            drafts.insert(d.id);
            Item {
                id: d.id.into(),
                title: d.title.into(),
                state: "Publish?".into(),
                mark: Some(Mark::Review),
                who: format!("draft by {}", who(d.updated_by)),
                age: age(d.updated_at, clock),
                yours: true,
                ..Item::default()
            }
        })
        .collect();
    let by_id: HashMap<&str, &DocRow> = docs.iter().map(|d| (d.id, d)).collect();
    for (id, change) in unread_about(inbox, "document") {
        let Some(d) = by_id.get(id).filter(|d| !drafts.contains(d.id)) else {
            continue;
        };
        let space = teams.iter().find(|t| Some(t.id.as_str()) == d.scope_id);
        items.push(Item {
            id: d.id.into(),
            title: d.title.into(),
            state: format!("Edited by {}", who(change.actor)),
            who: space.map_or_else(String::new, |t| t.name.clone()),
            age: age(change.at, clock),
            fresh: true,
            ..Item::default()
        });
    }
    items
}

/// What a tree row says beside its title: that it is an app, that it is a draft.
fn note_of(d: &DocRow) -> Option<&'static str> {
    match (d.html, d.proposed) {
        (true, true) => Some("app · draft"),
        (true, false) => Some("app"),
        (false, true) => Some("draft"),
        (false, false) => None,
    }
}

/// One space per team at the top, then each team's documents as they nest.
pub fn knowledge_tree(docs: &[DocRow], teams: &[Team]) -> Vec<Doc> {
    let mut sorted: Vec<&DocRow> = docs.iter().collect();
    sorted.sort_by(|a, b| {
        a.position
            .cmp(&b.position)
            .then_with(|| compare_words(a.title, b.title))
    });
    let mut roots: HashMap<&str, Vec<&DocRow>> = HashMap::new();
    let mut kids: HashMap<&str, Vec<&DocRow>> = HashMap::new();
    for d in sorted {
        match (d.parent_kind, d.parent_id, d.scope_id) {
            (None, _, Some(team)) => roots.entry(team).or_default().push(d),
            (Some("document"), Some(parent), _) => kids.entry(parent).or_default().push(d),
            _ => {}
        }
    }
    fn build<'a>(
        rows: &[&'a DocRow<'a>],
        kids: &HashMap<&'a str, Vec<&'a DocRow<'a>>>,
        seen: &mut HashSet<&'a str>,
    ) -> Vec<Doc> {
        let mut out = Vec::with_capacity(rows.len());
        for d in rows {
            if !seen.insert(d.id) {
                continue;
            }
            let children = kids
                .get(d.id)
                .map_or_else(Vec::new, |under| build(under, kids, seen));
            out.push(Doc {
                id: d.id.into(),
                title: d.title.into(),
                team: d.scope_id.unwrap_or("").into(),
                icon: d.icon.filter(|i| !i.is_empty()).map(str::to_owned),
                note: note_of(d),
                children,
                space: false,
            });
        }
        out
    }
    let mut seen = HashSet::with_capacity(docs.len());
    teams
        .iter()
        .map(|t| Doc {
            id: t.id.clone(),
            title: t.name.clone(),
            team: t.id.clone(),
            space: true,
            children: roots
                .get(t.id.as_str())
                .map_or_else(Vec::new, |under| build(under, &kids, &mut seen)),
            ..Doc::default()
        })
        .collect()
}

/// The first document down the tree, the way it reads top to bottom; team spaces are not pages.
pub fn first_doc(tree: &[Doc]) -> Option<&str> {
    tree.iter().find_map(|d| {
        if d.space {
            first_doc(&d.children)
        } else {
            Some(d.id.as_str())
        }
    })
}

/// Whether a message names you with an @mention.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "the bell's list draws this, in package 3.8")
)]
fn mentions(change: &Change, you: &str) -> bool {
    change.refs.and_then(Value::as_array).is_some_and(|refs| {
        refs.iter()
            .any(|r| string(r, "kind") == Some("mention") && string(r, "identityId") == Some(you))
    })
}

/// What a notification says happened, in words.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "the bell's list draws this, in package 3.8")
)]
pub fn note_what(change: &Change, names: &Names, you: &str) -> String {
    let who = names.get(change.actor).map_or("Someone", String::as_str);
    let message = change.kind == "message";
    match (change.object, change.message_type) {
        ("task", _) if change.state == Some("done") => format!("Task done · {who}"),
        ("task", _) if change.state == Some("blocked") => format!("{who} is stuck"),
        ("document", _) if change.status == Some("active") => format!("Published · {who}"),
        ("document", _) if change.kind == "changed" => format!("Edited by {who}"),
        ("thread", Some("review")) => format!("{who} raised a review"),
        ("thread", Some("questionnaire")) => format!("{who} asks"),
        (_, Some("huddle")) if message => format!("{who} started a huddle"),
        _ if message && mentions(change, you) => format!("Mentioned you · {who}"),
        _ if message => format!("New reply · {who}"),
        _ if change.kind == "created" => format!("New {} · {who}", change.object),
        _ => format!("{who} changed it"),
    }
}

/// While you focus on a document the conversation list holds still: how many conversations are new
/// or have moved since. `held` is when each was last active then, `now` is (id, last active).
pub fn new_since<'a>(
    held: &HashMap<String, String>,
    now: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> usize {
    now.into_iter()
        .filter(|&(id, at)| held.get(id).is_none_or(|was| at > was.as_str()))
        .count()
}

#[cfg(test)]
#[path = "sidebar_lists_tests.rs"]
mod tests;
