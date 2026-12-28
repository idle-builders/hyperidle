//! Workflows.tsx `StepEditor`: a step opened in place of its row. What is picked and typed lives
//! here; the step, the people and the workflow are read from the page each time it is drawn.

use super::words::{
    EVENT_CHOICES, Often, WEEK, cron_of, filled, list, starts_words, state_end, who_name,
};
use crate::State;
use crate::design::controls::FieldBinding;
use crate::design::{Theme, controls, controls::Css, controls::Kind, controls::Size};
use crate::design::{surfaces, theme};
use crate::reader::{object, string};
use crate::sidebar_lists::{Names, program_name};
use rune::{El, TextEdit, Tx, col, el, row, text};
use rune_json::Value;

/// Every task state, in the order of the old `STATE_WORDS`.
const STATES: [&str; 8] = [
    "proposed",
    "accepted",
    "hold",
    "in_progress",
    "blocked",
    "review",
    "done",
    "killed",
];
/// The states a step can wait for, most used first.
const STEP_STATES: [&str; 5] = ["done", "killed", "review", "blocked", "in_progress"];
const HINT: &str = "What this step does. Its task says what started it.";
/// The choice that stands for what the step already has.
const CURRENT: &str = "current";

#[derive(Clone, Copy, PartialEq)]
enum Starts {
    Hand,
    After,
    Time,
    Event,
}

pub(crate) struct Editor {
    /// The row it stands in; the number of steps for a new one.
    pub(super) index: usize,
    /// The step it was opened on.
    step: Option<String>,
    who: String,
    prompt: TextEdit,
    height: f32,
    starts: Starts,
    /// `None` keeps the schedule the step has.
    often: Option<Often>,
    day: &'static str,
    time: TextEdit,
    event: String,
    after: String,
    /// Empty waits for any change.
    becomes: String,
}

/// Every way something can happen, keyed by its words.
fn events() -> impl Iterator<Item = (String, &'static str, Option<&'static str>)> {
    EVENT_CHOICES.iter().flat_map(|(about, does)| {
        does.iter()
            .map(move |d| (format!("{about} {}", d.words), d.event, d.state))
    })
}

fn filter<'a>(step: Option<&'a Value>, field: &str) -> Option<&'a str> {
    step?.get("filter")?.get(field)?.as_str()
}

/// The choice that says the step's event and state, and whether it says less than the step does.
fn event_of(step: Option<&Value>) -> (Option<String>, bool) {
    let Some(event) = step.and_then(|s| string(s, "event")) else {
        return (None, false);
    };
    let state = filter(step, "state");
    let matching = events().find(|e| e.1 == event && e.2 == state).map(|e| e.0);
    let kept = !event.is_empty()
        && filter(step, "step").is_none_or(str::is_empty)
        && (matching.is_none() || filter(step, "objectId").is_some_and(|o| !o.is_empty()));
    (matching, kept)
}

fn who_key(who: &Value) -> String {
    let id = |field| string(who, field).unwrap_or_default();
    match id("type") {
        "program" => format!("program:{}", id("program")),
        "agent" => id("agentId").to_owned(),
        _ => id("userId").to_owned(),
    }
}

fn truthy(value: Option<&Value>) -> bool {
    value.is_some_and(|v| !v.is_null() && v.as_bool() != Some(false))
}

/// Whom a step can name: the programs, the team's agents, its people, and the one it has.
fn choices(
    users: &[Value],
    team: &str,
    step: Option<&Value>,
    names: &Names,
) -> Vec<(String, String, Value)> {
    let who =
        |kind: &str, field: &str, id: &str| object([("type", kind.into()), (field, id.into())]);
    let here: Vec<&Value> = users
        .iter()
        .filter(|u| {
            string(u, "role") != Some("system")
                && string(u, "status") != Some("retired")
                && !truthy(u.get("run"))
                && list(u, "teams")
                    .iter()
                    .any(|t| string(t, "id") == Some(team))
        })
        .collect();
    let person = |u: &Value, kind: &str, field: &str| {
        let id = string(u, "id").unwrap_or_default();
        let name = string(u, "name").unwrap_or_default();
        (id.to_owned(), name.to_owned(), who(kind, field, id))
    };
    let mut all: Vec<_> = ["claude", "codex"]
        .map(|p| {
            (
                format!("program:{p}"),
                program_name(p),
                who("program", "program", p),
            )
        })
        .into();
    all.extend(
        here.iter()
            .filter(|u| string(u, "kind") == Some("ai") && string(u, "status") != Some("inactive"))
            .map(|u| person(u, "agent", "agentId")),
    );
    all.extend(
        here.iter()
            .filter(|u| string(u, "kind") == Some("human"))
            .map(|u| person(u, "person", "userId")),
    );
    if let Some(had) = step.and_then(|s| s.get("who")) {
        let key = who_key(had);
        if !all.iter().any(|c| c.0 == key) {
            all.push((key, who_name(had, names), had.clone()));
        }
    }
    all
}

/// The steps another one can wait for: the others, and itself if it already waits for itself.
fn sources<'a>(steps: &'a [Value], step: Option<&Value>) -> Vec<(usize, &'a str)> {
    let own = step.and_then(|s| string(s, "id"));
    let waits = filter(step, "step");
    steps
        .iter()
        .enumerate()
        .filter_map(|(i, s)| Some((i, string(s, "id")?)))
        .filter(|(_, id)| Some(*id) != own || waits == Some(*id))
        .collect()
}

/// A step as it is sent back unchanged: its prompt is left out.
pub(super) fn as_input(step: &Value) -> Value {
    let kept = ["id", "who", "event", "filter", "schedule"]
        .into_iter()
        .filter_map(|key| {
            let value = step.get(key)?;
            let said = !value.is_null() && value.as_str() != Some("");
            said.then(|| (key.to_owned(), value.clone()))
        })
        .collect();
    Value::Object(kept)
}

/// Equal whatever order an object's fields are in.
fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len()
                && a.iter()
                    .all(|(k, v)| b.iter().any(|(had, w)| had == k && same(v, w)))
        }
        _ => a == b,
    }
}

impl Editor {
    pub(super) fn new(wf: &Value, index: usize) -> Self {
        let t = theme();
        let steps = list(wf, "steps");
        let step = steps.get(index);
        let before = index.checked_sub(1).and_then(|i| steps.get(i));
        let has = |field| step.and_then(|s| filled(s, field)).is_some();
        let waits = filter(step, "step");
        let starts = if waits.is_some_and(|s| !s.is_empty()) {
            Starts::After
        } else if has("schedule") {
            Starts::Time
        } else if has("event") {
            Starts::Event
        } else if step.is_none() && before.is_some() {
            Starts::After
        } else {
            Starts::Hand
        };
        let (matching, kept) = event_of(step);
        let event = if kept {
            CURRENT.to_owned()
        } else {
            matching.unwrap_or_else(|| events().next().map(|e| e.0).unwrap_or_default())
        };
        let after = waits
            .or_else(|| before.and_then(|s| string(s, "id")))
            .or_else(|| sources(steps, step).first().map(|s| s.1))
            .unwrap_or_default();
        let becomes = match waits {
            Some(s) if !s.is_empty() => filter(step, "state").unwrap_or_default(),
            _ => "done",
        };
        let who = step.and_then(|s| s.get("who"));
        let prompt = step.and_then(|s| string(s, "prompt")).unwrap_or_default();
        Self {
            index,
            step: step.and_then(|s| string(s, "id")).map(str::to_owned),
            who: who.map_or_else(|| "program:claude".to_owned(), who_key),
            prompt: TextEdit::new(prompt),
            height: prompt_height(&t),
            starts,
            often: (!has("schedule")).then_some(Often::Week),
            day: "Monday",
            time: TextEdit::new("09:00"),
            event,
            after: after.to_owned(),
            becomes: becomes.to_owned(),
        }
    }

    /// Whether the row it stands in still holds the step it was opened on.
    pub(super) fn fits(&self, wf: &Value) -> bool {
        let now = list(wf, "steps")
            .get(self.index)
            .and_then(|s| string(s, "id"));
        now == self.step.as_deref()
    }

    /// What starts the step, as it is sent; `None` while it is not all there.
    fn trigger(&self, step: Option<&Value>) -> Option<Vec<(String, Value)>> {
        let field = |key: &str, value: Value| (key.to_owned(), value);
        let had = |key| step.and_then(|s| s.get(key)).filter(|v| !v.is_null());
        match self.starts {
            Starts::Hand => Some(Vec::new()),
            Starts::Time => {
                let schedule = match self.often {
                    None => step.and_then(|s| filled(s, "schedule"))?.to_owned(),
                    Some(often) => cron_of(often, self.day, &controls::clock(&self.time.text)?),
                };
                Some(vec![field("schedule", schedule.into())])
            }
            Starts::After => {
                if self.after.is_empty() {
                    return None;
                }
                let unchanged = filter(step, "step") == Some(&self.after)
                    && filter(step, "state").unwrap_or_default() == self.becomes;
                let filter = match had("filter").filter(|_| unchanged) {
                    Some(filter) => filter.clone(),
                    None => {
                        let mut parts = vec![field("step", self.after.as_str().into())];
                        if !self.becomes.is_empty() {
                            parts.push(field("state", self.becomes.as_str().into()));
                        }
                        Value::Object(parts)
                    }
                };
                Some(vec![
                    field("event", "task.changed".into()),
                    field("filter", filter),
                ])
            }
            Starts::Event => {
                let (matching, kept) = event_of(step);
                let event = step.and_then(|s| filled(s, "event"));
                if let Some(event) = event
                    && filter(step, "step").is_none_or(str::is_empty)
                    && (self.event == CURRENT || (!kept && Some(&self.event) == matching.as_ref()))
                {
                    let mut parts = vec![field("event", event.into())];
                    parts.extend(had("filter").map(|f| field("filter", f.clone())));
                    return Some(parts);
                }
                let (_, event, state) = events().find(|e| e.0 == self.event)?;
                let mut parts = vec![field("event", event.into())];
                parts.extend(state.map(|s| field("filter", object([("state", s.into())]))));
                Some(parts)
            }
        }
    }

    /// The step as it would be saved; `None` while nobody or no trigger is picked.
    pub(super) fn draft(&self, wf: &Value, users: &[Value], names: &Names) -> Option<Value> {
        let step = list(wf, "steps").get(self.index);
        let team = string(wf, "teamId").unwrap_or_default();
        let (_, _, who) = choices(users, team, step, names)
            .into_iter()
            .find(|c| c.0 == self.who)?;
        let mut fields: Vec<(String, Value)> = step
            .and_then(|s| s.get("id"))
            .map(|id| ("id".to_owned(), id.clone()))
            .into_iter()
            .collect();
        fields.push(("who".to_owned(), who));
        fields.extend(self.trigger(step)?);
        let had = step.and_then(|s| string(s, "prompt")).unwrap_or_default();
        // A browser textarea reports both CRLF and lone CR as one newline after an edit.
        let mut prompt = self.prompt.text.as_str();
        let normalized;
        if prompt != had && prompt.contains('\r') {
            normalized = prompt.replace("\r\n", "\n").replace('\r', "\n");
            prompt = &normalized;
        }
        if prompt != had {
            fields.push(("prompt".to_owned(), prompt.into()));
        }
        Some(Value::Object(fields))
    }
}

/// The old text area's three rows.
fn prompt_height(t: &Theme) -> f32 {
    3. * t.t_body.line_height + 2. * (t.sp_2 + t.line_w)
}

fn editor(s: &mut State) -> Option<&mut Editor> {
    s.navigation.workflow.open.as_mut()?.editor.as_mut()
}

fn change(s: &mut State, change: impl FnOnce(&mut Editor)) {
    if let Some(editor) = editor(s) {
        change(editor);
    }
}

/// app.css `.wf-line`: what a line is about, and its controls; one over the other when narrow.
fn line(label: &str, content: El, narrow: bool) -> El {
    let t = theme();
    let said = (!label.is_empty()).then(|| {
        let said = text(label.to_owned()).font(t.t_meta).color(t.ink_3).wrap();
        // The old `Prompt` is a label: a press on it goes to the text area.
        if label == "Prompt" {
            said.on_press(|_: &mut State, tx: &mut Tx| tx.focus("wf-prompt", false))
        } else {
            said
        }
    });
    if narrow {
        col().w_full().gap(t.sp_1).children(said).child(content)
    } else {
        row()
            .w_full()
            .items_center()
            .gap(t.sp_3)
            .child(el().w(96.).children(said)) // app.css .wf-line
            .child(content.grow(1.).shrink().min_w(0.))
    }
}

/// One of the old `select.in`s. Return sends the form, as on a browser's closed select.
fn select(
    key: &'static str,
    label: &str,
    current: &str,
    options: &[(&str, &str)],
    saving: bool,
    wide: bool,
    pick: impl Fn(&mut Editor, &str) + 'static,
) -> El {
    let picking = move |s: &mut State, id: &str, _: &mut Tx| change(s, |e| pick(e, id));
    let picked = controls::form_select(
        key,
        label,
        current,
        options,
        wide,
        State::save_step,
        picking,
    )
    .disabled(saving);
    // What Chrome does to a disabled select.
    if saving { picked.opacity(0.7) } else { picked }
}

/// The line under `Starts` for the way that is on.
fn starts_line(open: &Editor, wf: &Value, saving: bool) -> Option<El> {
    let t = theme();
    let steps = list(wf, "steps");
    let step = steps.get(open.index);
    let said = |words: &str| text(words.to_owned()).font(t.t_body).color(t.ink_2);
    let words = || row().flex_wrap().items_center().gap(t.sp_2);
    let current = step.map(|s| starts_words(s, steps)).unwrap_or_default();
    Some(match open.starts {
        Starts::Hand => return None,
        Starts::After => {
            let numbers: Vec<(&str, String)> = sources(steps, step)
                .into_iter()
                .map(|(i, id)| (id, format!("step {}", i + 1)))
                .collect();
            let numbers: Vec<(&str, &str)> =
                numbers.iter().map(|(id, n)| (*id, n.as_str())).collect();
            let waits = filter(step, "step").is_some_and(|s| !s.is_empty());
            let state = filter(step, "state").filter(|s| !s.is_empty());
            let rare = state.is_some_and(|s| !STEP_STATES.contains(&s));
            let states: &[&str] = if rare { &STATES } else { &STEP_STATES };
            let states: Vec<(&str, String)> = states
                .iter()
                .map(|s| (*s, format!("is {}", state_end(s))))
                .collect();
            let any = (waits && state.is_none()).then_some(("", "changes"));
            let states: Vec<(&str, &str)> = any
                .into_iter()
                .chain(states.iter().map(|(id, n)| (*id, n.as_str())))
                .collect();
            words()
                .child(said("When"))
                .child(select(
                    "wf-which",
                    "Which step",
                    &open.after,
                    &numbers,
                    saving,
                    false,
                    |e, id| e.after = id.to_owned(),
                ))
                .child(select(
                    "wf-becomes",
                    "Becomes",
                    &open.becomes,
                    &states,
                    saving,
                    false,
                    |e, id| e.becomes = id.to_owned(),
                ))
        }
        Starts::Time => {
            let had = step.and_then(|s| filled(s, "schedule")).is_some();
            let often: Vec<(&str, &str)> = had
                .then_some((CURRENT, current.as_str()))
                .into_iter()
                .chain([
                    ("day", "Every day"),
                    ("week", "Every week"),
                    ("month", "Every month on day 1"),
                ])
                .collect();
            let now = match open.often {
                None => CURRENT,
                Some(Often::Day) => "day",
                Some(Often::Week) => "week",
                Some(Often::Month) => "month",
            };
            let mut line = words().child(select(
                "wf-often",
                "How often",
                now,
                &often,
                saving,
                false,
                |e, id| {
                    e.often = match id {
                        "day" => Some(Often::Day),
                        "week" => Some(Often::Week),
                        "month" => Some(Often::Month),
                        _ => None,
                    }
                },
            ));
            if open.often == Some(Often::Week) {
                let days = WEEK.map(|day| (day, day));
                line = line.child(said("on")).child(select(
                    "wf-day",
                    "Day",
                    open.day,
                    &days,
                    saving,
                    false,
                    |e, id| {
                        if let Some(day) = WEEK.iter().find(|day| **day == id) {
                            e.day = day;
                        }
                    },
                ));
            }
            if open.often.is_some() {
                let time =
                    controls::unhinted(controls::unspelled(&open.time, "wf-time", "Time (UTC)"))
                        .bind_field(|s: &mut State| editor(s).map(|e| &mut e.time))
                        .on_submit(State::save_step)
                        .disabled(saving);
                let time = controls::time::<State>(&open.time, "wf-time", time).disabled(saving);
                line = line.child(said("at")).child(time).child(said("UTC"));
            }
            line
        }
        Starts::Event => {
            let (_, kept) = event_of(step);
            let keys: Vec<String> = events().map(|e| e.0).collect();
            let options: Vec<(&str, &str)> = kept
                .then_some((CURRENT, current.as_str()))
                .into_iter()
                .chain(keys.iter().map(|k| (k.as_str(), k.as_str())))
                .collect();
            // app.css `.wf-line select.in`: alone on its line it is as wide as the line.
            col().child(select(
                "wf-event",
                "What happens",
                &open.event,
                &options,
                saving,
                true,
                |e, id| e.event = id.to_owned(),
            ))
        }
    })
}

/// The open step. `users` are everyone.
pub(super) fn view(
    open: &Editor,
    wf: &Value,
    users: &[Value],
    names: &Names,
    saving: bool,
    narrow: bool,
) -> El {
    let t = theme();
    let steps = list(wf, "steps");
    let step = steps.get(open.index);
    let team = string(wf, "teamId").unwrap_or_default();
    let has_sources = !sources(steps, step).is_empty();

    let ways = [
        (Starts::Hand, "hand", "By hand"),
        (Starts::After, "step", "After a step"),
        (Starts::Time, "time", "At a time"),
        (Starts::Event, "event", "When something happens"),
    ];
    let ways = ways
        .into_iter()
        .filter(|(way, ..)| *way != Starts::After || has_sources)
        .map(|(way, key, words)| {
            controls::chip(format!("wf-starts-{key}"), words, open.starts == way)
                .disabled(saving)
                .on_press(move |s: &mut State| change(s, |e| e.starts = way))
        });
    let mut form = vec![line("Starts", controls::chips().children(ways), narrow)];
    form.extend(
        starts_line(open, wf, saving).map(|content| line("", content, narrow).key("wf-trigger")),
    );

    let who = choices(users, team, step, names)
        .into_iter()
        .enumerate()
        .map(|(i, (key, name, _))| {
            controls::chip(format!("wf-who-{i}"), &name, open.who == key)
                .disabled(saving)
                .on_press(move |s: &mut State| change(s, |e| e.who = key.clone()))
        });
    form.push(line("Who", controls::chips().children(who), narrow));

    let area = controls::area(&open.prompt, "wf-prompt", "Prompt", HINT, open.height)
        .bind_field(|s: &mut State| editor(s).map(|e| &mut e.prompt))
        .disabled(saving);
    let area = controls::area_box(&open.prompt, "wf-prompt", open.height, area);
    let area = surfaces::resizable(
        area,
        "wf-prompt-grip",
        open.height,
        72., // app.css .wf-prompt
        |s: &mut State, height, _| change(s, |e| e.height = height),
    );
    form.push(line("Prompt", area, narrow));

    let draft = open.draft(wf, users, names);
    let changed = step
        .zip(draft.as_ref())
        .is_some_and(|(step, draft)| !same(draft, &as_input(step)));
    let id = step.and_then(|s| string(s, "id"));
    let linked = id.is_some_and(|id| {
        steps
            .iter()
            .any(|s| string(s, "id") != Some(id) && filter(Some(s), "step") == Some(id))
    });
    let mut buttons = row()
        .w_full()
        .flex_wrap()
        .items_center()
        .justify_end()
        .gap(t.sp_3);
    if step.is_some() && steps.len() > 1 && !linked {
        let remove =
            surfaces::quiet_words("wf-drop", "Remove this step").on_press(State::remove_step);
        let remove = surfaces::quiet_state("wf-drop-around", remove, saving).self_center();
        buttons = buttons.child(remove).child(el().grow(1.));
    }
    if step.is_some() {
        let words = if changed { "Save to run" } else { "Run it now" };
        let run = surfaces::quiet_words("wf-run", words).on_press(State::run_step);
        let run = surfaces::quiet_state("wf-run-around", run, saving || changed || draft.is_none())
            .self_center();
        buttons = buttons.child(run);
    }
    let cancel = controls::btn(Kind::Plain, Size::Normal, "wf-step-cancel", "Cancel")
        .on_press(State::close_step);
    let cancel = cancel.off(saving);
    let done = if step.is_some() { "Save" } else { "Add step" };
    let save =
        controls::btn(Kind::Accent, Size::Normal, "wf-step-save", done).on_press(State::save_step);
    let save = save.off(saving || draft.is_none());
    form.push(buttons.child(cancel).child(save));
    if linked {
        let said = "Change the steps that start after this one before removing it.";
        form.push(text(said).font(t.t_meta).color(t.ink_3).wrap());
    }

    let number = text((open.index + 1).to_string())
        .font(t.t_data)
        .color(t.ink_3);
    let form = col().gap(t.sp_3).children(form);
    let parts = if narrow {
        col().gap(t.sp_3).child(number).child(form.w_full())
    } else {
        row()
            .items_start()
            .gap(t.sp_3)
            .child(el().w(28.).child(number)) // app.css .wf-edit
            .child(form.grow(1.).shrink().min_w(0.))
    };
    let card = parts
        .key("wf-editor")
        .role("group")
        .focusable(true)
        .tab_index(-1)
        .no_focus_ring()
        .w_full()
        .my(t.sp_2)
        .padding(t.sp_4)
        .radius(t.r)
        .fill(t.surface);
    t.sh_1
        .iter()
        .fold(card, |card, &shadow| card.box_shadow(shadow))
}

impl State {
    /// Opens the step in row `index`, or with the number of steps, a new one.
    pub(super) fn open_step(&mut self, index: usize, tx: &mut Tx) {
        let Some(open) = &mut self.navigation.workflow.open else {
            return;
        };
        if open.saving {
            return;
        }
        let Some(editor) = open.workflow().map(|wf| Editor::new(wf, index)) else {
            return;
        };
        open.editor = Some(editor);
        // Tab goes on from here, as after the old row's button is gone.
        tx.focus("wf-editor", false);
    }

    fn close_step(&mut self, tx: &mut Tx) {
        tx.blur();
        if let Some(open) = &mut self.navigation.workflow.open {
            open.editor = None;
        }
    }
}
