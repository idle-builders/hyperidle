//! Workflows.tsx: a team's list of workflows with the examples (`TeamWorkflows`), and a
//! workflow's page (`WorkflowScreen`), whose steps open in place (`editor`).

mod editor;
pub(crate) mod words;

use crate::design::content::collapse_space;
use crate::design::controls::FieldBinding;
use crate::design::{controls, controls::Css, controls::Kind, controls::Size, marks, page};
use crate::design::{surfaces, theme};
use crate::load::{Answer, Call, Load};
use crate::people::page::{rows, start};
use crate::reader::{object, string};
use crate::route::{Page, Route};
use crate::sidebar_lists::Names;
use crate::{
    State,
    app::Session,
    navigation::{self, Destination, Pending},
};
use rune::{Cx, El, TextEdit, Tx, col, row};
use serde_json::Value;
use words::{filled, full_names, list, loop_words, starts_words, who_name, workflow_row};

const ADD_FAILED: &str = "Could not add the workflow.";
const UPDATE_FAILED: &str = "Could not update the workflow.";
const MOST_STEPS: usize = 20;

/// A team's list on its page. It lives as long as the team is known there.
pub(crate) struct List {
    pub(crate) found: Load,
    team: String,
    examples: bool,
    saving: bool,
    problem: Option<String>,
    tried: bool,
    /// Local changes only. The team's revision covers reads.
    pub(crate) rev: u64,
    visit: u64,
}

impl List {
    pub(crate) fn new(wake: &Option<rune::Waker>, session: &Session, team: &str) -> Self {
        let found = start(wake, session, "search_workflows", list_input(team), &[]);
        Self {
            found,
            team: team.into(),
            examples: false,
            saving: false,
            problem: None,
            tried: false,
            rev: 0,
            visit: crate::work::next_rev(),
        }
    }

    pub(crate) fn poll(&mut self, team: &str, session: &Session) -> bool {
        if self.team != team {
            self.team = team.into();
            self.found.set_input(list_input(team));
        }
        self.found.reconnect(&session.link);
        let changed = self.found.poll();
        if changed && self.found.problem().is_none() {
            self.tried = false;
        }
        changed
    }

    fn touch(&mut self) {
        self.rev += 1;
    }
}

fn list_input(team: &str) -> Value {
    object([("teamIds", Value::Array(vec![team.into()]))])
}

#[derive(Default)]
pub struct Panel {
    open: Option<Open>,
    /// What is typed in the name's field.
    name: TextEdit,
}

struct Open {
    id: String,
    found: Load,
    users: Load,
    /// The last answer to a change; it wins over what was read.
    saved: Option<Value>,
    naming: bool,
    problem: Option<String>,
    saving: bool,
    tried: bool,
    visit: u64,
    editor: Option<editor::Editor>,
    /// The step last run from here.
    ran: Option<String>,
}

impl Open {
    fn workflow(&self) -> Option<&Value> {
        self.saved
            .as_ref()
            .or_else(|| rows(Some(&self.found)).first())
    }
}

impl Panel {
    pub(crate) fn reread(&mut self) {
        if let Some(open) = &mut self.open {
            open.users.reload();
        }
    }

    #[cfg(test)]
    pub(crate) fn set_name(&mut self, words: &str) {
        self.name = TextEdit::new(words);
    }
}

/// What a change does once it is answered.
enum Change {
    Add,
    Name,
    Paused,
    /// A step saved, added or removed.
    Steps,
    /// Runs that step.
    Run(String),
    /// Leads there once it is removed.
    Remove(Route),
}

impl Change {
    fn fallback(&self) -> &'static str {
        match self {
            Self::Add => ADD_FAILED,
            _ => UPDATE_FAILED,
        }
    }
}

/// An `edit_workflow` under way. It goes where it leads even after the page was left.
pub(crate) struct Writing {
    visit: u64,
    change: Change,
    pending: Pending<Answer>,
}

impl State {
    /// Opens `/workflows/<id>`. The same workflow keeps what was read.
    pub(crate) fn open_workflow(&mut self, id: String, tx: &mut Tx) {
        let Ok(session) = self.status.clone() else {
            return;
        };
        if self.navigation.destination == Destination::Workflow
            && self
                .navigation
                .workflow
                .open
                .as_ref()
                .is_some_and(|open| open.id == id)
        {
            return;
        }
        if !self.open_destination(Destination::Workflow, None, tx) {
            return;
        }
        tx.scroll_to_instant(page::SCROLL, 0., 0.);
        let input = object([("ids", Value::Array(vec![id.as_str().into()]))]);
        self.navigation.workflow.open = Some(Open {
            found: start(&self.wake, &session, "search_workflows", input, &[]),
            users: start(&self.wake, &session, "search_users", object([]), &["users"]),
            id,
            saved: None,
            naming: false,
            problem: None,
            saving: false,
            tried: false,
            visit: crate::work::next_rev(),
            editor: None,
            ran: None,
        });
    }

    pub(crate) fn poll_workflow(&mut self) -> bool {
        let Ok(session) = &self.status else {
            return false;
        };
        let Some(open) = &mut self.navigation.workflow.open else {
            return false;
        };
        let mut changed = false;
        for load in [&mut open.found, &mut open.users] {
            load.reconnect(&session.link);
            changed |= load.poll();
        }
        if open.found.problem().is_none() && open.workflow().is_some() {
            open.tried = false;
        }
        changed
    }

    pub(crate) fn workflow_changed(&mut self, topic: &str) {
        if let Some(open) = &mut self.navigation.workflow.open {
            open.users.changed(topic);
        }
    }

    /// Sends one `edit_workflow`. What could not be sent is answered at once.
    fn send_workflow(&mut self, visit: u64, change: Change, input: Value) {
        if !self.navigation.same_session(&self.status) {
            return self.suspend_screens();
        }
        let sent = self
            .status
            .as_ref()
            .ok()
            .zip(self.commands.as_ref())
            .and_then(|(session, commands)| {
                navigation::dispatch(commands, session, Call("edit_workflow", input))
            });
        match sent {
            Some(pending) => self.navigation.places.workflow_writes.push(Writing {
                visit,
                change,
                pending,
            }),
            None => self.workflow_answered(visit, &change, Err(change.fallback().into())),
        }
    }

    pub(crate) fn poll_workflow_writes(&mut self, tx: &mut Tx) -> bool {
        let mut done = Vec::new();
        let mut waiting = Vec::new();
        for write in std::mem::take(&mut self.navigation.places.workflow_writes) {
            match write.pending.try_answer(navigation::UNSENT) {
                Some(answer) => done.push((write.visit, write.change, answer)),
                None => waiting.push(write),
            }
        }
        self.navigation.places.workflow_writes = waiting;
        let changed = !done.is_empty();
        for (visit, change, answer) in done {
            // A refusal in the server's words; no answer in the page's own.
            let answer = match answer {
                Ok(Some(Ok(data))) => Ok(data),
                Ok(Some(Err(why))) => Err(why.unwrap_or_else(|| change.fallback().into())),
                Ok(None) | Err(_) => Err(change.fallback().into()),
            };
            let ok = answer.is_ok();
            let made = answer
                .as_ref()
                .ok()
                .and_then(|data| string(data.as_array()?.first()?, "id"))
                .map(str::to_owned);
            self.workflow_answered(visit, &change, answer);
            match change {
                Change::Add => {
                    if let Some(id) = made {
                        self.go(Page::Workflow { id }.into(), tx);
                    }
                }
                Change::Remove(to) if ok => {
                    self.go(to, tx);
                }
                _ => {}
            }
        }
        changed
    }

    /// Says what came of a change on whichever of the list and the page asked for it.
    fn workflow_answered(&mut self, visit: u64, change: &Change, answer: Result<Value, String>) {
        if let Some(list) = self.navigation.team.list_mut()
            && list.visit == visit
        {
            list.saving = false;
            list.problem = answer.as_ref().err().cloned();
            list.touch();
        }
        let Some(open) = &mut self.navigation.workflow.open else {
            return;
        };
        if open.visit != visit {
            return;
        }
        open.saving = false;
        match answer {
            Ok(data) => {
                match change {
                    Change::Name => open.naming = false,
                    Change::Steps => open.editor = None,
                    Change::Run(step) => {
                        open.ran = Some(step.clone());
                        open.editor = None;
                    }
                    _ => {}
                }
                if let Some(saved) = data.as_array().and_then(|rows| rows.first()) {
                    // The old page keeps the row number even when it falls past the last
                    // row. A different step or a row returning to view opens afresh.
                    if let Some(editor) = &open.editor {
                        let index = editor.index;
                        let hidden = open
                            .workflow()
                            .is_some_and(|wf| index > list(wf, "steps").len());
                        if hidden || !editor.fits(saved) {
                            open.editor = Some(editor::Editor::new(saved, index));
                        }
                    }
                    open.saved = Some(saved.clone());
                }
            }
            Err(why) => open.problem = Some(why),
        }
    }

    /// `add` on a team's list: one workflow, and then its page.
    fn add_workflow(&mut self, add: Value) {
        let Some(list) = self.navigation.team.list_mut() else {
            return;
        };
        if list.saving {
            return;
        }
        list.saving = true;
        list.problem = None;
        list.touch();
        let visit = list.visit;
        let input = object([("add", Value::Array(vec![add]))]);
        self.send_workflow(visit, Change::Add, input);
    }

    /// One change of the open page. Nothing more is taken while it is saved.
    fn change_workflow(&mut self, change: Change, field: &str, value: Value) {
        let Some(open) = &mut self.navigation.workflow.open else {
            return;
        };
        if open.saving {
            return;
        }
        open.saving = true;
        open.problem = None;
        let visit = open.visit;
        let input = object([(field, Value::Array(vec![value]))]);
        self.send_workflow(visit, change, input);
    }

    fn editing_step(&self) -> Option<(&editor::Editor, &Value, &[Value])> {
        let open = self.navigation.workflow.open.as_ref()?;
        Some((
            open.editor.as_ref()?,
            open.workflow()?,
            rows(Some(&open.users)),
        ))
    }

    /// Saves the open step, or adds it, among the others as they are.
    fn save_step(&mut self, tx: &mut Tx) {
        let Some((editor, wf, users)) = self.editing_step() else {
            return;
        };
        let Some(draft) = editor.draft(wf, users, &full_names(users)) else {
            return;
        };
        let mut steps: Vec<Value> = list(wf, "steps").iter().map(editor::as_input).collect();
        match steps.get_mut(editor.index) {
            Some(step) => *step = draft,
            None => steps.push(draft),
        }
        self.send_steps(steps, tx);
    }

    fn remove_step(&mut self, tx: &mut Tx) {
        let Some((editor, wf, _)) = self.editing_step() else {
            return;
        };
        let index = editor.index;
        let steps = list(wf, "steps")
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != index)
            .map(|(_, step)| editor::as_input(step))
            .collect();
        self.send_steps(steps, tx);
    }

    fn send_steps(&mut self, steps: Vec<Value>, tx: &mut Tx) {
        let Some(open) = &self.navigation.workflow.open else {
            return;
        };
        let Some(id) = open.workflow().and_then(|wf| string(wf, "id")) else {
            return;
        };
        let change = object([("id", id.into()), ("steps", Value::Array(steps))]);
        tx.blur();
        self.change_workflow(Change::Steps, "change", change);
    }

    fn run_step(&mut self, tx: &mut Tx) {
        let Some((editor, wf, _)) = self.editing_step() else {
            return;
        };
        let step = list(wf, "steps").get(editor.index);
        let Some(id) = step.and_then(|s| string(s, "id")).map(str::to_owned) else {
            return;
        };
        tx.blur();
        self.change_workflow(Change::Run(id.clone()), "run", id.as_str().into());
    }

    fn save_name(&mut self, tx: &mut Tx) {
        let panel = &self.navigation.workflow;
        let Some(open) = &panel.open else {
            return;
        };
        let name = panel
            .name
            .text
            .trim_matches(crate::design::content::js_space);
        let Some(id) = open.workflow().and_then(|wf| string(wf, "id")) else {
            return;
        };
        if name.is_empty() || open.saving {
            return;
        }
        tx.blur();
        let change = object([("id", id.into()), ("name", name.into())]);
        self.change_workflow(Change::Name, "change", change);
    }
}

/// The section on a team's page. `users` are everyone, `you` the reader.
pub(crate) fn team_list(open: &List, users: &[Value], you: &str) -> El {
    let t = theme();
    let names = full_names(users);
    let mut parts = vec![page::wf_h("Workflows")];
    if open.found.problem().is_some() {
        let why = open.found.reason().unwrap_or_default();
        parts.push(surfaces::failed(
            "wf-failed",
            "Workflows",
            why,
            open.tried,
            |s: &mut State, _| {
                if let Some(list) = s.navigation.team.list_mut() {
                    list.tried = true;
                    list.found.reload();
                    list.touch();
                }
            },
        ));
    }
    let found = rows(Some(&open.found));
    if !found.is_empty() {
        let lines = found.iter().map(|wf| {
            let id = string(wf, "id").unwrap_or_default();
            let name = string(wf, "name").unwrap_or_default();
            let (steps, end) = workflow_row(wf, &names);
            let to: Route = Page::Workflow { id: id.into() }.into();
            let name = collapse_space(name);
            let line = page::wf_row(format!("wf-row-{id}"), &name, &steps, &end);
            line.on_press(move |s: &mut State, tx: &mut Tx| {
                s.go(to.clone(), tx);
            })
        });
        parts.push(page::wf_rows(lines).key("wf-rows"));
    }
    let team = open.team.clone();
    let add = page::wf_add("wf-add", "Add a workflow").on_press(move |s: &mut State| {
        let program = object([("type", "program".into()), ("program", "claude".into())]);
        let step = object([("who", program)]);
        s.add_workflow(object([
            ("teamId", team.as_str().into()),
            ("name", "New workflow".into()),
            ("steps", Value::Array(vec![step])),
        ]));
    });
    let add = surfaces::quiet_state("wf-add-around", add, open.saving);
    let or = controls::words_button("wf-or", "or start from an example", t.ink_3, t.ink_2)
        .expanded(open.examples)
        .on_press(|s: &mut State| {
            if let Some(list) = s.navigation.team.list_mut() {
                list.examples = !list.examples;
                list.touch();
            }
        });
    parts.push(
        row()
            .key("wf-foot")
            .flex_wrap()
            .items_baseline()
            .gap(t.sp_4)
            .mt(t.sp_3)
            .child(add)
            .child(or),
    );
    if open.examples {
        // The ids are made again for each press, as the old page's are for each draw.
        let titles = examples("", "").map(|(title, _)| title);
        let chips = titles.into_iter().enumerate().map(|(i, title)| {
            let (team, you) = (open.team.clone(), you.to_owned());
            controls::chip_button(format!("wf-example-{i}"), title)
                .disabled(open.saving)
                .on_press(move |s: &mut State| {
                    if let Some((_, add)) = examples(&team, &you).into_iter().nth(i) {
                        s.add_workflow(add);
                    }
                })
        });
        parts.push(controls::chips().mt(t.sp_2).children(chips));
    }
    if let Some(problem) = open.problem.as_deref().filter(|p| !p.is_empty()) {
        parts.push(page::wf_problem(problem).key("wf-problem"));
    }
    col()
        .key("wf-list")
        .role("region")
        .label("Workflows")
        .w_full()
        .max_w(page::MEASURE)
        .children(parts)
}

fn examples(team: &str, you: &str) -> [(&'static str, Value); 3] {
    words::workflow_examples(team, you, || {
        crate::draft::new_key().expect("system randomness")
    })
}

fn kind_chip() -> El {
    marks::chip(marks::Chip::Quiet, "Workflow").self_center()
}

pub(crate) fn view(state: &State, cx: &Cx<State>, base: El) -> El {
    let Some(open) = &state.navigation.workflow.open else {
        return base;
    };
    let gone = open.found.data().is_some() && open.workflow().is_none();
    if open.found.problem().is_some() || gone {
        let why = open.found.reason().unwrap_or("It is gone.");
        let failed = surfaces::failed(
            "failed",
            "This workflow",
            why,
            open.tried,
            |s: &mut State, _| {
                if let Some(open) = &mut s.navigation.workflow.open {
                    open.tried = true;
                    open.found.reload();
                }
            },
        );
        return base.child(page::detail(
            Some(page::detail_head([kind_chip()])),
            [failed],
        ));
    }
    let Some(wf) = open.workflow() else {
        return base.child(page::detail(None, []));
    };
    let paused = wf.get("paused").and_then(Value::as_bool) == Some(true);
    let stand = page::doc_state(if paused { "Paused" } else { "On" });
    let head = page::detail_head([kind_chip(), stand]);
    let narrow = page::pane_at_most(cx, page::NARROW_AT);
    let typed = &state.navigation.workflow.name;
    let body = body(open, wf, paused, narrow, typed);
    base.child(page::detail(Some(head), [body]))
}

fn body(open: &Open, wf: &Value, paused: bool, narrow: bool, typed: &TextEdit) -> El {
    let t = theme();
    let users = rows(Some(&open.users));
    let names = full_names(users);
    let id = string(wf, "id").unwrap_or_default().to_owned();
    let team = crate::plugins::teams(users)
        .into_iter()
        .find(|team| Some(team.id.as_str()) == string(wf, "teamId"));
    let called = team.as_ref().map_or("Team", |team| &team.name);
    let to: Route = match &team {
        Some(team) => Page::Team {
            name: team.name.clone(),
        }
        .into(),
        None => Page::Work.into(),
    };
    let there = to.clone();
    let crumb = page::wf_crumb("wf-team", called).on_press(move |s: &mut State, tx: &mut Tx| {
        s.go(there.clone(), tx);
    });
    let name = string(wf, "name").unwrap_or_default();
    let title = if open.naming {
        name_form(typed, open.saving)
    } else {
        let had = name.to_owned();
        let shown = collapse_space(name);
        page::wf_name(
            "wf-name",
            &shown,
            open.saving,
            move |s: &mut State, tx: &mut Tx| {
                // Tab starts at the field, but opening the form does not start typing.
                tx.focus("wf-title", false);
                s.navigation.workflow.name = TextEdit::new(&had);
                if let Some(open) = &mut s.navigation.workflow.open {
                    open.naming = true;
                }
            },
        )
    };
    let mut parts = vec![
        page::wf_crumb_line(crumb, "· Workflows").key("wf-crumb"),
        title.key("wf-title"),
        page::wf_h("Steps").key("wf-steps-h"),
        steps(open, wf, users, &names, narrow).key("wf-steps"),
    ];
    let count = list(wf, "steps").len();
    if open.editor.is_none() && count < MOST_STEPS {
        let add = page::wf_add("wf-add-step", "Add a step")
            .on_press(move |s: &mut State, tx: &mut Tx| s.open_step(count, tx));
        parts.push(surfaces::quiet_state("wf-add-step-around", add, open.saving).self_start());
    }
    if let Some(problem) = open.problem.as_deref().filter(|p| !p.is_empty()) {
        parts.push(page::wf_problem(problem).key("wf-problem"));
    }
    let switched = id.clone();
    let pause = surfaces::quiet_words(
        "wf-pause",
        if paused {
            "Turn it back on"
        } else {
            "Pause it"
        },
    )
    .on_press(move |s: &mut State| {
        let change = object([
            ("id", switched.as_str().into()),
            ("paused", (!paused).into()),
        ]);
        s.change_workflow(Change::Paused, "change", change);
    });
    let remove = surfaces::quiet_words("wf-remove", "Remove this workflow").on_press(
        move |s: &mut State| {
            let change = Change::Remove(to.clone());
            s.change_workflow(change, "remove", id.as_str().into());
        },
    );
    parts.push(
        row()
            .flex_wrap()
            .gap(t.sp_5)
            .mt(t.sp_6)
            .child(surfaces::quiet_state("wf-pause-around", pause, open.saving))
            .child(surfaces::quiet_state(
                "wf-remove-around",
                remove,
                open.saving,
            )),
    );
    page::wf_page(parts)
}

/// The steps as rows, the open one as its editor, and a new one after them.
fn steps(open: &Open, wf: &Value, users: &[Value], names: &Names, narrow: bool) -> El {
    let steps = list(wf, "steps");
    let edited = open.editor.as_ref();
    let editor_at = |i: usize| {
        edited
            .filter(|e| e.index == i)
            .map(|e| editor::view(e, wf, users, names, open.saving, narrow))
    };
    let lines = steps.iter().enumerate().map(|(i, step)| {
        if let Some(editor) = editor_at(i) {
            return editor;
        }
        let who = who_name(step.get("who").unwrap_or(&Value::Null), names);
        // The old page shows line ends and runs of spaces as one space.
        let what = collapse_space(filled(step, "prompt").unwrap_or("No prompt yet."));
        let line = page::WfStep {
            on: &starts_words(step, steps),
            n: &(i + 1).to_string(),
            who: &who,
            what: &what,
            end: &loop_words(steps, i),
            started: open.ran.is_some() && open.ran.as_deref() == string(step, "id"),
        };
        let step = page::wf_step(format!("wf-step-{i}"), line, narrow)
            .disabled(open.saving)
            .on_press(move |s: &mut State, tx: &mut Tx| s.open_step(i, tx));
        if open.saving {
            row()
                .key(format!("wf-step-{i}-around"))
                .w_full()
                .hover_fill(theme().sunk)
                .child(step)
        } else {
            step
        }
    });
    page::wf_rows(lines.chain(editor_at(steps.len())))
}

/// The name as a field with Cancel and Save. Nothing but spaces is not sent.
fn name_form(typed: &TextEdit, saving: bool) -> El {
    let input = controls::input(typed, "wf-name-input", "Workflow name")
        .disabled(saving)
        .bind_field(|s: &mut State| Some(&mut s.navigation.workflow.name))
        .on_key_preview(|_: &mut State, event, _| event.key == rune::Key::Escape)
        .on_submit(|s: &mut State, tx| s.save_name(tx));
    let cancel = controls::btn(Kind::Plain, Size::Normal, "wf-cancel", "Cancel").on_press(
        |s: &mut State, tx: &mut Tx| {
            tx.blur();
            if let Some(open) = &mut s.navigation.workflow.open {
                open.naming = false;
            }
        },
    );
    let save = controls::btn(Kind::Accent, Size::Normal, "wf-save", "Save")
        .on_press(|s: &mut State, tx: &mut Tx| s.save_name(tx));
    let acts = [cancel.off(saving), save.off(saving)];
    page::wf_name_form(input, acts)
        .focusable(true)
        .tab_index(-1)
}

#[cfg(test)]
#[path = "workflows/page_tests.rs"]
mod tests;
