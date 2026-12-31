//! What the workflow pages and every "when does it start" say (workflow-page.ts, and the schedule
//! and event words of people-page.ts). Rows are the server's JSON; nothing here reads a clock.

use crate::design::content::js_space;
use crate::reader::{object, string};
use crate::sidebar_lists::{Names, program_name};
use serde_json::Value;

/// The rows of a list field; none when it is missing.
pub(crate) fn list<'a>(value: &'a Value, field: &str) -> &'a [Value] {
    value
        .get(field)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}

/// A text field that says something: JavaScript reads an empty one as none.
pub(crate) fn filled<'a>(value: &'a Value, field: &str) -> Option<&'a str> {
    string(value, field).filter(|text| !text.is_empty())
}

/// The first letter as a capital, or small, the way `charAt(0)` sees it: a letter outside the
/// first 65,536 is two halves to JavaScript, and neither half changes case.
pub(crate) fn first_cased(text: &str, upper: bool) -> String {
    let mut letters = text.chars();
    let Some(first) = letters.next() else {
        return String::new();
    };
    let mut out = if first.len_utf16() == 2 {
        first.to_string()
    } else if upper {
        first.to_uppercase().collect()
    } else {
        first.to_lowercase().collect()
    };
    out.push_str(letters.as_str());
    out
}

const DAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];

/// "Every Monday at 07:00", "Every day at 08:00", "Every month on day 1 at 08:00"; any other
/// schedule as it is written.
pub fn cron_words(schedule: &str) -> String {
    let fields: Vec<&str> = schedule.split(js_space).filter(|f| !f.is_empty()).collect();
    let field = |i: usize| fields.get(i).copied();
    let simple = |i: usize| field(i).filter(|f| f.bytes().all(|b| b.is_ascii_digit()));
    let written = || schedule.to_owned();
    let (Some(minute), Some(hour), Some("*")) = (simple(0), simple(1), field(3)) else {
        return written();
    };
    let at = format!("{hour:0>2}:{minute:0>2}");
    match (field(2), field(4)) {
        (Some("*"), Some("*")) => format!("Every day at {at}"),
        (Some("*"), Some(_)) => match simple(4).and_then(|d| d.parse::<f64>().ok()) {
            Some(day) => format!("Every {} at {at}", DAYS[(day % 7.0) as usize]),
            None => written(),
        },
        (Some(_), Some("*")) => match simple(2) {
            Some(day) => format!("Every month on day {day} at {at}"),
            None => written(),
        },
        _ => written(),
    }
}

/// The days as the "At a time" rows offer them.
pub const WEEK: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Often {
    Day,
    Week,
    Month,
}

/// JavaScript's `Number(text)` as it is written back into a schedule: nothing is 0, and what is
/// no number is `NaN`.
fn js_number(text: &str) -> String {
    let radix = |marks: [&str; 2], base| {
        let digits = marks.iter().find_map(|m| text.strip_prefix(m))?;
        let plain = !digits.starts_with(['+', '-']);
        let n = plain
            .then(|| u64::from_str_radix(digits, base).ok())
            .flatten();
        Some(n.map(|n| n as f64))
    };
    let number = radix(["0x", "0X"], 16)
        .or_else(|| radix(["0o", "0O"], 8))
        .or_else(|| radix(["0b", "0B"], 2))
        .unwrap_or_else(|| match text {
            "" => Some(0.0),
            "Infinity" | "+Infinity" => Some(f64::INFINITY),
            "-Infinity" => Some(f64::NEG_INFINITY),
            // Rust also reads `inf` and `nan`, which JavaScript does not.
            _ => text
                .bytes()
                .all(|b| b.is_ascii_digit() || b".eE+-".contains(&b))
                .then(|| text.parse().ok())
                .flatten(),
        });
    match number {
        None => "NaN".into(),
        Some(f64::INFINITY) => "Infinity".into(),
        Some(f64::NEG_INFINITY) => "-Infinity".into(),
        Some(n) if n == 0.0 => "0".into(),
        Some(n) if n.abs() >= 1e21 => format!("{n:e}").replace('e', "e+"),
        Some(n) if n.abs() < 1e-6 => format!("{n:e}"),
        Some(n) => n.to_string(),
    }
}

/// The schedule the "At a time" row stands for. `time` is "08:30"; the month form is on its 1st.
pub fn cron_of(often: Often, day: &str, time: &str) -> String {
    let number = |text: &str| js_number(text.trim_matches(js_space));
    let mut parts = time.split(':');
    let hour = parts.next().unwrap_or("8");
    let minute = parts.next().unwrap_or("0");
    let at = format!("{} {}", number(minute), number(hour));
    match often {
        Often::Day => format!("{at} * * *"),
        Often::Month => format!("{at} 1 * *"),
        Often::Week => format!(
            "{at} * * {}",
            DAYS.iter().position(|d| *d == day).unwrap_or(0)
        ),
    }
}

/// What a follow event is about, in the order it is offered.
const EVENT_WORDS: [(&str, &str); 13] = [
    ("task.created", "A task is created"),
    ("task.changed", "A task changes"),
    ("thread.created", "A thread starts"),
    ("thread.message", "A thread gets a message"),
    ("thread.changed", "A thread changes"),
    ("document.created", "A document is created"),
    ("document.changed", "A document changes"),
    ("user.created", "Someone joins the team"),
    ("user.changed", "Someone's set-up changes"),
    ("review.raised_for_me", "A review is raised for me"),
    ("mention.of_me", "Someone mentions me"),
    ("started.done_or_stuck", "A task I started is done or stuck"),
    ("followed.changed", "Something I follow changes"),
];

/// Empty for an event this app does not know.
pub fn event_words(event: &str) -> &'static str {
    EVENT_WORDS
        .iter()
        .find_map(|(key, words)| (*key == event).then_some(*words))
        .unwrap_or("")
}

/// One way something can happen, as the reasons dialog offers it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Choice {
    pub words: &'static str,
    pub event: &'static str,
    /// The task state it waits for; only an agent can be started by one.
    pub state: Option<&'static str>,
}

const fn choice(words: &'static str, event: &'static str) -> Choice {
    Choice {
        words,
        event,
        state: None,
    }
}

/// What can happen: what, then each way it can happen.
pub const EVENT_CHOICES: [(&str, &[Choice]); 4] = [
    (
        "A task",
        &[
            choice("is created", "task.created"),
            choice("changes", "task.changed"),
            Choice {
                words: "is done",
                event: "task.changed",
                state: Some("done"),
            },
        ],
    ),
    (
        "A thread",
        &[
            choice("starts", "thread.created"),
            choice("gets a message", "thread.message"),
        ],
    ),
    (
        "A document",
        &[
            choice("is created", "document.created"),
            choice("changes", "document.changed"),
        ],
    ),
    ("Someone", &[choice("joins the team", "user.created")]),
];

/// What the reasons dialog can add: a person is not offered a state, nor what `have` already says
/// (the words of the rows above).
pub fn offered(agent: bool, have: &[&str]) -> Vec<(&'static str, Vec<Choice>)> {
    EVENT_CHOICES
        .iter()
        .map(|(about, does)| {
            let does = does
                .iter()
                .filter(|d| {
                    agent
                        || (d.state.is_none() && !have.contains(&&*format!("{about} {}", d.words)))
                })
                .copied()
                .collect::<Vec<_>>();
            (*about, does)
        })
        .filter(|(_, does)| !does.is_empty())
        .collect()
}

/// A task state as the end of "Step 2 is …".
pub fn state_end(state: &str) -> &'static str {
    match state {
        "proposed" => "proposed",
        "accepted" => "accepted",
        "hold" => "on hold",
        "in_progress" => "under way",
        "blocked" => "blocked",
        "review" => "in review",
        "done" => "done",
        "killed" => "stopped",
        _ => "",
    }
}

fn filter_field<'a>(step: &'a Value, field: &str) -> Option<&'a str> {
    step.get("filter")?.get(field)?.as_str()
}

/// When a step starts, in words; empty for by hand. `steps` are the workflow's, to number one.
pub fn workflow_when(step: &Value, steps: &[Value]) -> String {
    if let Some(schedule) = filled(step, "schedule") {
        return cron_words(schedule);
    }
    let Some(event) = filled(step, "event") else {
        return String::new();
    };
    let state = filter_field(step, "state").filter(|s| !s.is_empty());
    if let Some(after) = filter_field(step, "step") {
        let which = steps
            .iter()
            .position(|s| string(s, "id") == Some(after))
            .map_or_else(
                || "An earlier step".to_owned(),
                |n| format!("Step {}", n + 1),
            );
        return match state {
            Some(state) => format!("{which} is {}", state_end(state)),
            None => format!("{which} changes"),
        };
    }
    match state {
        Some(state) if event == "task.changed" => format!("A task is {}", state_end(state)),
        _ => event_words(event).to_owned(),
    }
}

/// The reason shown beside an agent's workflow.
pub fn agent_trigger(step: &Value, steps: &[Value]) -> String {
    let when = workflow_when(step, steps);
    if when.is_empty() {
        "By hand".into()
    } else {
        when
    }
}

/// A step's who, by name: a program by its own name, anyone else by theirs.
pub fn who_name(who: &Value, names: &Names) -> String {
    let id = match string(who, "type") {
        Some("program") => return program_name(string(who, "program").unwrap_or("")),
        Some("agent") => string(who, "agentId"),
        _ => string(who, "userId"),
    };
    id.and_then(|id| names.get(id))
        .map_or_else(|| "Someone who left".to_owned(), String::clone)
}

/// When a step starts; "By hand" when nothing starts it on its own. A schedule is in UTC.
pub fn starts_words(step: &Value, steps: &[Value]) -> String {
    let words = workflow_when(step, steps);
    if words.is_empty() {
        return "By hand".into();
    }
    if filled(step, "schedule").is_some() {
        return format!("{words} UTC");
    }
    let only = filter_field(step, "objectId")
        .filter(|o| !o.is_empty())
        .map_or_else(String::new, |o| format!(" (only {o})"));
    format!("When {}{only}", first_cased(&words, false))
}

/// The steps in one line: "Claude → Codex → Finn".
pub fn steps_line(steps: &[Value], names: &Names) -> String {
    steps
        .iter()
        .map(|s| who_name(s.get("who").unwrap_or(&Value::Null), names))
        .collect::<Vec<_>>()
        .join(" → ")
}

/// At the end of step `i`'s row: each earlier step that starts again when this one's task
/// changes, "Back to 1 when stopped".
pub fn loop_words(steps: &[Value], i: usize) -> String {
    let Some(here) = steps.get(i).and_then(|s| string(s, "id")) else {
        return String::new();
    };
    steps[..i]
        .iter()
        .enumerate()
        .filter(|(_, s)| filter_field(s, "step") == Some(here))
        .map(
            |(j, s)| match filter_field(s, "state").filter(|s| !s.is_empty()) {
                Some(state) => format!("Back to {} when {}", j + 1, state_end(state)),
                None => format!("Back to {} when it changes", j + 1),
            },
        )
        .collect::<Vec<_>>()
        .join(" · ")
}

/// Every user's whole name by id, as the workflow pages name people.
pub fn full_names(users: &[Value]) -> Names {
    users
        .iter()
        .filter_map(|u| Some((string(u, "id")?.to_owned(), string(u, "name")?.to_owned())))
        .collect()
}

/// A workflow's row on its team's page: its steps in one line, and what stands at the end.
pub fn workflow_row(workflow: &Value, names: &Names) -> (String, String) {
    let steps = list(workflow, "steps");
    let end = if workflow.get("paused").and_then(Value::as_bool) == Some(true) {
        "Paused".into()
    } else {
        let mut triggers = steps
            .iter()
            .filter(|s| filter_field(s, "step").is_none_or(str::is_empty))
            .filter(|s| filled(s, "event").is_some() || filled(s, "schedule").is_some());
        match (triggers.next(), triggers.next()) {
            (None, _) => "By hand".into(),
            (Some(first), None) => starts_words(first, steps),
            _ => "Multiple triggers".into(),
        }
    };
    (steps_line(steps, names), end)
}

/// The examples a team can start from, by name.
pub const EXAMPLES: [&str; 3] = [
    "Ship a change",
    "Upgrade dependencies every Monday",
    "Codex checks Claude",
];

/// What `edit_workflow` adds for the example `at`. Each names only programs and the person
/// adding it.
pub fn workflow_example(
    at: usize,
    team: &str,
    you: &str,
    mut new_id: impl FnMut() -> String,
) -> Value {
    let program = |p: &str| object([("type", "program".into()), ("program", p.into())]);
    let after = |step: &str, state: &str| object([("step", step.into()), ("state", state.into())]);
    let added = |name: &str, steps: Vec<Value>| {
        object([
            ("teamId", team.into()),
            ("name", name.into()),
            ("steps", Value::Array(steps)),
        ])
    };
    let changed = |id: Option<&str>, who: Value, filter: Value, prompt: &str| {
        let mut fields = Vec::new();
        if let Some(id) = id {
            fields.push(("id".to_owned(), id.into()));
        }
        fields.extend([
            ("who".to_owned(), who),
            ("event".to_owned(), "task.changed".into()),
            ("filter".to_owned(), filter),
            ("prompt".to_owned(), prompt.into()),
        ]);
        Value::Object(fields.into_iter().collect())
    };
    match at {
        0 => {
            let (build, check) = (new_id(), new_id());
            added(
                "Ship a change",
                vec![
                    changed(
                        Some(&build),
                        program("claude"),
                        after(&check, "killed"),
                        "Build what the task asks and open a pull request. If the review that fired you stopped its task, read why and fix it.",
                    ),
                    changed(
                        Some(&check),
                        program("codex"),
                        after(&build, "done"),
                        "Review the pull request from the task that fired you. If it is good, mark your task done; if not, say why in your notes and stop your task.",
                    ),
                    changed(
                        None,
                        object([("type", "person".into()), ("userId", you.into())]),
                        after(&check, "done"),
                        "Look at the result and mark this task done when you are happy.",
                    ),
                ],
            )
        }
        1 => added(
            "Upgrade dependencies",
            vec![object([
                ("who", program("codex")),
                ("schedule", "0 9 * * 1".into()),
                (
                    "prompt",
                    "Upgrade the dependencies and open a pull request.".into(),
                ),
            ])],
        ),
        _ => {
            let write = new_id();
            added(
                "Second opinion",
                vec![
                    object([
                        ("id", write.as_str().into()),
                        ("who", program("claude")),
                        ("prompt", "Do the work.".into()),
                    ]),
                    changed(
                        None,
                        program("codex"),
                        after(&write, "done"),
                        "Check the work from the task that fired you and say what you found.",
                    ),
                ],
            )
        }
    }
}
