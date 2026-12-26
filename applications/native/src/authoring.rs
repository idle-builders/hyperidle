use super::*;
use crate::design::controls::{Css, accent, button, input};
use rune::TextEdit;

const CHOICES_ERR: &str = "Teams and people unavailable. Close and reopen to try again.";
const UNKNOWN: &str = "Outcome unknown. Try again, or refresh workflows. It won’t be saved twice.";
const NOT_LOADED: &str = "Other workflows are not loaded. Refresh to see them.";
const TRIGGERS: &[(&str, &str)] = &[
    ("Manual", ""),
    ("Task created", "task.created"),
    ("Task changed", "task.changed"),
    ("Schedule", ""),
    ("Conversation created", "thread.created"),
    ("Message posted", "thread.message"),
    ("Conversation changed", "thread.changed"),
    ("Document created", "document.created"),
    ("Document changed", "document.changed"),
    ("Person added", "user.created"),
    ("Person changed", "user.changed"),
];
const PROGRAMS: [&str; 2] = ["claude", "codex"];
#[derive(Clone, Debug, PartialEq, Eq)]
enum Actor {
    Member(bool, String),
    Program(String),
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct Filter {
    step: Option<String>,
    state: Option<String>,
}
const STATES: &str = "proposed accepted hold in_progress blocked review done killed";

type Teams = Vec<(String, String)>;
type Actors = Vec<(String, String, bool)>;

fn id_of<'a>(v: &'a Value, f: &str) -> Option<&'a str> {
    string(v, f).filter(|s| !s.trim().is_empty())
}

fn parse_who(v: &Value) -> Option<Actor> {
    (v.as_object()?.len() == 2).then_some(())?;
    match string(v, "type") {
        Some("program") => Some(Actor::Program(
            id_of(v, "program").filter(|p| PROGRAMS.contains(p))?.into(),
        )),
        Some("person") => Some(Actor::Member(false, id_of(v, "userId")?.into())),
        Some("agent") => Some(Actor::Member(true, id_of(v, "agentId")?.into())),
        _ => None,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Spec {
    team: String,
    name: String,
    prompt: String,
    trigger: usize,
    schedule: String,
    who: Actor,
    existing: Option<(String, String, bool)>,
    tail: Vec<Spec>,
    filter: Option<Filter>,
}

fn parse_editable(row: &Value) -> Option<Spec> {
    let steps = row.get("steps")?.as_array()?;
    if steps.is_empty() || steps.len() > 20 {
        return None;
    }
    let (mut ids, mut specs) = (HashSet::new(), Vec::with_capacity(steps.len()));
    for step in steps {
        if !ids.insert(id_of(step, "id")?) {
            return None;
        }
        let filter = match step.get("filter").filter(|v| !v.is_null()) {
            Some(f) if matches!(string(step, "event"), Some("task.changed" | "task.created")) => {
                let obj = f.as_object()?;
                let dep = string(f, "step");
                let state = string(f, "state");
                if obj.len() != usize::from(dep.is_some()) + usize::from(state.is_some())
                    || state.is_some_and(|v| !STATES.split_whitespace().any(|x| x == v))
                    || (dep.is_some() && string(step, "event") != Some("task.changed"))
                    || dep.is_some_and(|id| {
                        id_of(step, "id") == Some(id)
                            || !steps.iter().any(|s| id_of(s, "id") == Some(id))
                    })
                {
                    return None;
                }
                Some(Filter {
                    step: dep.map(str::to_owned),
                    state: state.map(str::to_owned),
                })
            }
            None => None,
            _ => return None,
        };
        let (mut single, mut clean) = (row.clone(), step.clone());
        clean.as_object_mut()?.retain(|(k, _)| k != "filter");
        single.as_object_mut()?.retain(|(k, _)| k != "steps");
        single
            .as_object_mut()?
            .push(("steps".into(), Value::Array(vec![clean])));
        let mut spec = parse_single(&single)?;
        spec.filter = filter;
        specs.push(spec);
    }
    let mut head = specs.remove(0);
    head.tail = specs;
    Some(head)
}

fn parse_single(row: &Value) -> Option<Spec> {
    let [step] = row.get("steps")?.as_array()? else {
        return None;
    };
    if step.get("filter").is_some_and(|v| !v.is_null()) {
        return None;
    }
    let ev = step.get("event").filter(|v| !v.is_null());
    let sc = step.get("schedule").filter(|v| !v.is_null());
    let (trigger, schedule) = match (ev, sc) {
        (Some(v), None) => (
            TRIGGERS
                .iter()
                .position(|(_, key)| !key.is_empty() && Some(*key) == v.as_str())?,
            String::new(),
        ),
        (None, Some(v)) => (3, v.as_str()?.trim().to_owned()),
        (None, None) => (0, String::new()),
        _ => return None,
    };
    if trigger == 3 && schedule.is_empty() {
        return None;
    }
    Some(Spec {
        tail: vec![],
        filter: None,
        team: id_of(row, "teamId")?.into(),
        name: non_empty(row, "name")?.into(),
        prompt: string(step, "prompt")?.into(),
        trigger,
        schedule,
        who: parse_who(step.get("who")?)?,
        existing: Some((
            id_of(row, "id")?.into(),
            id_of(step, "id")?.into(),
            row.get("paused").and_then(Value::as_bool)?,
        )),
    })
}

pub(super) fn editable(row: &Value) -> bool {
    parse_editable(row).is_some()
}

impl Spec {
    fn step_payload(&self) -> Value {
        let (t, k, id) = match &self.who {
            Actor::Member(true, id) => ("agent", "agentId", id),
            Actor::Member(false, id) => ("person", "userId", id),
            Actor::Program(id) => ("program", "program", id),
        };
        let mut step = vec![
            ("who", object([("type", t.into()), (k, id.as_str().into())])),
            ("prompt", self.prompt.as_str().into()),
        ];
        if let Some((_, sid, _)) = &self.existing {
            step.push(("id", sid.as_str().into()));
        }
        if self.trigger == 3 {
            step.push(("schedule", self.schedule.as_str().into()));
        } else if self.trigger != 0 {
            step.push(("event", TRIGGERS[self.trigger].1.into()));
        }
        if let Some(filter) = &self.filter {
            let mut f = Vec::new();
            if let Some(id) = &filter.step {
                f.push(("step", id.as_str().into()));
            }
            if let Some(state) = &filter.state {
                f.push(("state", state.as_str().into()));
            }
            step.push(("filter", dict(f)));
        }
        dict(step)
    }

    fn payload(&self) -> Value {
        let mut steps = vec![self.step_payload()];
        steps.extend(self.tail.iter().map(Self::step_payload));
        let mut row = vec![
            ("name", self.name.as_str().into()),
            ("steps", Value::Array(steps)),
        ];
        let kind = if let Some((id, _, _)) = &self.existing {
            row.push(("id", id.as_str().into()));
            "change"
        } else {
            row.push(("teamId", self.team.as_str().into()));
            "add"
        };
        object([(kind, Value::Array(vec![dict(row)]))])
    }

    fn matches_step(&self, g: &Self) -> bool {
        g.who == self.who
            && g.prompt == self.prompt
            && g.trigger == self.trigger
            && g.schedule == self.schedule
            && g.filter == self.filter
            && self
                .existing
                .as_ref()
                .is_none_or(|(_, s, _)| g.existing.as_ref().is_some_and(|e| e.1 == *s))
    }

    fn confirms(&self, row: &Value) -> bool {
        let Some(g) = parse_editable(row) else {
            return false;
        };
        let paused = self.existing.as_ref().is_some_and(|e| e.2);
        g.tail.len() == self.tail.len()
            && self
                .tail
                .iter()
                .zip(&g.tail)
                .all(|(w, got)| w.matches_step(got))
            && self.matches_step(&g)
            && g.name == self.name
            && g.team == self.team
            && g.existing.as_ref().is_some_and(|e| e.2 == paused)
            && self
                .existing
                .as_ref()
                .is_none_or(|e| g.existing.as_ref() == Some(e))
    }
}

fn parse_choices(data: &Value, caller: &str) -> navigation::Result<(Teams, Actors)> {
    let rows = data.as_array().ok_or(CHOICES_ERR)?;
    let (mut mine, mut all, mut actors) = (Teams::new(), Teams::new(), Actors::new());
    let (mut ms, mut as_, mut us) = (HashSet::new(), HashSet::new(), HashSet::new());
    for p in rows {
        let Some(id) = id_of(p, "id") else { continue };
        for t in p
            .get("teams")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let (Some(tid), Some(tn)) = (id_of(t, "id"), non_empty(t, "name")) else {
                continue;
            };
            if id == caller && ms.insert(tid) {
                mine.push((tid.into(), tn.into()));
            }
            if as_.insert(tid) {
                all.push((tid.into(), tn.into()));
            }
        }
        let Some(name) = non_empty(p, "name") else {
            continue;
        };
        let skip = string(p, "role") == Some("system")
            || p.get("run").and_then(Value::as_bool) == Some(true);
        let ai = match (skip, string(p, "kind"), string(p, "status")) {
            (false, Some("human"), Some("active" | "idle" | "inactive")) => false,
            (false, Some("ai"), Some("active" | "idle")) => true,
            _ => continue,
        };
        if us.insert(id) {
            actors.push((id.into(), name.into(), ai));
        }
    }
    let mut teams = if mine.is_empty() { all } else { mine };
    teams.sort_by_key(|(id, n)| (n.to_lowercase(), id.clone()));
    Ok((teams, actors))
}

enum Out {
    Choices(Teams, Actors),
    Saved(Workflow),
}
struct AuthorRequest(Option<(Spec, crate::transport::WriteKey)>);

impl Request for AuthorRequest {
    type Output = Out;
    fn writes(&self) -> bool {
        self.0.is_some()
    }
    fn run(self, client: &Client, session: &Session) -> navigation::Result<Out> {
        let Some((spec, key)) = self.0 else {
            let v = post(
                client,
                &session.link,
                "/api/actions/search_users",
                object([]),
            )
            .map_err(|_| CHOICES_ERR)?;
            let (t, a) = parse_choices(&v, &session.user)?;
            return Ok(Out::Choices(t, a));
        };
        let d = key
            .write(|| {
                post(
                    client,
                    &session.link,
                    "/api/actions/edit_workflow",
                    spec.payload(),
                )
            })
            .map_err(|_| UNKNOWN)?;
        if !d
            .as_array()
            .is_some_and(|r| r.len() == 1 && spec.confirms(&r[0]))
        {
            return Err(UNKNOWN);
        }
        let mut rows = parse(&d).map_err(|_| UNKNOWN)?;
        (rows.len() == 1)
            .then(|| Out::Saved(rows.pop().unwrap()))
            .ok_or(UNKNOWN)
    }
}

#[derive(Default)]
pub(super) struct Editor {
    key: crate::transport::WriteKey,
    pub(super) open: bool,
    pub(super) uncertain: bool,
    name: TextEdit,
    prompt: TextEdit,
    schedule: TextEdit,
    trigger: usize,
    team: String,
    /// Teams of the agent this was opened for; the first one the person shares is chosen.
    agent_teams: Vec<String>,
    who: Option<Actor>,
    existing: Option<(String, String, bool)>,
    tail: Vec<Spec>,
    chain_prompts: Vec<TextEdit>,
    schedules: Vec<TextEdit>,
    filter: Option<Filter>,
    teams: Teams,
    actors: Actors,
    choices_failed: bool,
    pending: Option<(bool, Pending<Out>)>,
    notice: Option<&'static str>,
}

impl Editor {
    pub(super) fn pending(&self) -> bool {
        self.pending.is_some()
    }
    pub(super) fn preediting(&self) -> bool {
        self.open
            && ([&self.name, &self.prompt, &self.schedule]
                .iter()
                .any(|f| f.preedit().is_some())
                || self
                    .chain_prompts
                    .iter()
                    .chain(&self.schedules)
                    .any(|f| f.preedit().is_some()))
    }
    fn is_eligible(&self, w: &Actor) -> bool {
        match w {
            Actor::Program(program) => PROGRAMS.contains(&program.as_str()),
            Actor::Member(ai, id) => self
                .actors
                .iter()
                .any(|(key, _, kind)| kind == ai && key == id),
        }
    }
    fn last_saved(&self) -> Option<&(String, String, bool)> {
        self.tail
            .last()
            .map_or(self.existing.as_ref(), |s| s.existing.as_ref())
    }
    fn can_append(&self) -> bool {
        self.existing.is_some() && self.tail.len() < 19 && self.last_saved().is_some()
    }
    fn step_referenced(&self, i: usize) -> bool {
        self.tail
            .get(i)
            .and_then(|s| s.existing.as_ref())
            .is_some_and(|(_, sid, _)| {
                self.filter
                    .as_ref()
                    .is_some_and(|f| f.step.as_ref() == Some(sid))
                    || self.tail.iter().any(|s| {
                        s.filter
                            .as_ref()
                            .is_some_and(|f| f.step.as_ref() == Some(sid))
                    })
            })
    }
    pub(super) fn close(&mut self, tx: &mut Tx) {
        if matches!(self.pending, Some((true, _))) {
            return;
        }
        let target = if self.uncertain {
            "workflows-refresh".into()
        } else if let Some((id, _, _)) = &self.existing {
            format!("workflow-edit-{id}")
        } else {
            "workflow-new".into()
        };
        *self = Self {
            uncertain: self.uncertain,
            notice: self.uncertain.then_some(UNKNOWN),
            ..Default::default()
        };
        tx.focus(target, false);
    }
    fn spec(&self) -> Option<Spec> {
        let name = self.name.text.trim();
        let sched = if self.trigger == 3 {
            self.schedule.text.trim()
        } else {
            ""
        };
        if name.is_empty() || self.team.trim().is_empty() || (self.trigger == 3 && sched.is_empty())
        {
            return None;
        }
        let who = self.who.as_ref().filter(|w| self.is_eligible(w))?.clone();
        if !self.tail.iter().all(|s| self.is_eligible(&s.who)) {
            return None;
        }
        Some(Spec {
            tail: self
                .tail
                .iter()
                .zip(&self.chain_prompts)
                .enumerate()
                .map(|(i, (s, p))| {
                    let mut s = s.clone();
                    s.prompt = p.text.clone();
                    if s.trigger == 3 {
                        s.schedule = self.schedules.get(i)?.text.trim().to_owned();
                        if s.schedule.is_empty() {
                            return None;
                        }
                    }
                    Some(s)
                })
                .collect::<Option<_>>()?,
            filter: self.filter.clone(),
            team: self.team.clone(),
            name: name.into(),
            prompt: self.prompt.text.clone(),
            trigger: self.trigger,
            schedule: sched.into(),
            who,
            existing: self.existing.clone(),
        })
    }
}

pub(super) fn can_edit(s: &State) -> bool {
    let p = &s.navigation.routines;
    p.pending.is_none() && !p.editor.pending() && !p.editor.uncertain
}

impl State {
    fn ed(&mut self) -> &mut Editor {
        &mut self.navigation.routines.editor
    }

    pub(crate) fn new_agent_routine(&mut self, id: String, teams: Vec<String>, tx: &mut Tx) {
        if self.open_destination(Destination::Workflows, "workflow-name", tx) {
            self.open_author(None, tx);
            self.navigation.routines.notice = Some(NOT_LOADED);
            let editor = self.ed();
            editor.agent_teams = teams;
            editor.who = Some(Actor::Member(true, id));
            editor.trigger = 3;
        }
    }

    pub(super) fn open_author(&mut self, row: Option<Value>, tx: &mut Tx) {
        if self.navigation.destination != Destination::Workflows {
            return;
        }
        if !self.navigation.same_session(&self.status) {
            self.suspend_screens();
            tx.clear_text_selection();
            return;
        }
        if !can_edit(self) {
            return;
        }
        let mut ed = Editor {
            open: true,
            ..Default::default()
        };
        if let Some(row) = row {
            let Some(p) = parse_editable(&row) else {
                return;
            };
            (ed.name, ed.prompt, ed.schedule) = (
                TextEdit::new(&p.name),
                TextEdit::new(&p.prompt),
                TextEdit::new(&p.schedule),
            );
            ed.chain_prompts = p.tail.iter().map(|p| TextEdit::new(&p.prompt)).collect();
            ed.schedules = p.tail.iter().map(|s| TextEdit::new(&s.schedule)).collect();
            ed.tail = p.tail;
            ed.filter = p.filter;
            (ed.trigger, ed.team, ed.who, ed.existing) =
                (p.trigger, p.team, Some(p.who), p.existing);
        }
        if let (Ok(s), Some(c)) = (&self.status, &self.commands)
            && let Some(p) = navigation::dispatch(c, s, AuthorRequest(None))
        {
            ed.pending = Some((false, p));
        } else {
            (ed.choices_failed, ed.notice) = (true, Some(CHOICES_ERR));
        }
        self.navigation.routines.removing = None;
        self.navigation.routines.editor = ed;
        tx.focus("workflow-name", false);
    }

    fn save_author(&mut self) {
        if !self.navigation.same_session(&self.status)
            || !can_edit(self)
            || self.ed().choices_failed
            || self.ed().preediting()
        {
            return;
        }
        let Some(spec) = self.ed().spec() else {
            self.ed().notice = Some("Choose team and actor, and enter name and trigger.");
            return;
        };
        let key = self.ed().key.clone();
        if let (Ok(s), Some(c)) = (&self.status, &self.commands)
            && let Some(p) = navigation::dispatch(c, s, AuthorRequest(Some((spec, key))))
        {
            (self.ed().notice, self.ed().pending) = (None, Some((true, p)));
        } else {
            self.ed().notice = Some(ERROR);
        }
    }

    pub(super) fn poll_author(&mut self, tx: &mut Tx) -> bool {
        let Some((saving, slot)) = self.ed().pending.take() else {
            return false;
        };
        let mut opt = Some(slot);
        let Some(res) = Pending::poll(&mut opt, if saving { UNKNOWN } else { CHOICES_ERR }) else {
            self.ed().pending = Some((saving, opt.unwrap()));
            return false;
        };
        let p = &mut self.navigation.routines;
        match (saving, res) {
            (false, Ok(Out::Choices(t, a))) => {
                (p.editor.teams, p.editor.actors, p.editor.choices_failed) = (t, a, false);
                let mut teams = p.editor.teams.iter();
                if let Some((id, _)) = teams.find(|(id, _)| p.editor.agent_teams.contains(id)) {
                    p.editor.team = id.clone();
                }
                if p.editor.notice == Some(CHOICES_ERR) {
                    p.editor.notice = None;
                }
            }
            (false, res) => {
                (p.editor.choices_failed, p.editor.notice) =
                    (true, Some(res.err().unwrap_or(CHOICES_ERR)))
            }
            (true, Ok(Out::Saved(wf))) => {
                let id = wf.id.clone();
                if let Some(r) = p.rows.iter_mut().find(|r| r.id == id) {
                    *r = wf;
                } else {
                    p.rows.push(wf);
                }
                p.notice = p.notice.filter(|n| *n == NOT_LOADED);
                p.editor = Editor {
                    notice: Some("Workflow saved. Confirmed result below."),
                    ..Default::default()
                };
                tx.focus(format!("workflow-edit-{id}"), false);
            }
            (true, _) => {
                (p.editor.uncertain, p.editor.notice) = (true, Some(UNKNOWN));
                tx.focus("workflows-refresh", false);
            }
        }
        true
    }
}

fn pick(key: String, label: &str, disabled: bool, f: impl Fn(&mut Editor) + 'static) -> El {
    button(key, label)
        .aria_off(disabled)
        .on_press(move |s: &mut State| {
            if can_edit(s) {
                f(s.ed());
            }
        })
}

fn set_dependency(filter: &mut Option<Filter>, step: Option<String>) {
    let state = filter.take().and_then(|f| f.state);
    *filter = (state.is_some() || step.is_some()).then_some(Filter { step, state });
}
fn set_state(filter: &mut Option<Filter>, want: &Option<Filter>) {
    let step = filter.take().and_then(|f| f.step);
    *filter = want.clone();
    set_dependency(filter, step);
}
fn same_state(filter: &Option<Filter>, want: &Option<Filter>) -> bool {
    filter.as_ref().and_then(|f| f.state.as_ref()) == want.as_ref().and_then(|f| f.state.as_ref())
}

/// Each task state a step can wait for on any task: its key, words and filter.
fn state_choices() -> impl Iterator<Item = (&'static str, String, Option<Filter>)> {
    std::iter::once(("", "Any task state".into(), None)).chain(STATES.split(' ').map(|state| {
        let filter = Filter {
            step: None,
            state: Some(state.into()),
        };
        (
            state,
            format!("Task is {}", state.replace('_', " ")),
            Some(filter),
        )
    }))
}

pub(super) fn view(state: &State) -> El {
    let e = &state.navigation.routines.editor;
    let (locked, muted, mark) = (!can_edit(state), Color::srgb(MUTED), |on| {
        if on { "✓ " } else { "" }
    });
    let mut form = col().gap(8.).w_full();
    if let Some(msg) = e.notice {
        form = form.child(text(msg).key("workflow-author-notice").color(muted).wrap());
    }
    if !e.open {
        return form.child(
            button("workflow-new", "New workflow")
                .aria_off(locked)
                .on_press(|s: &mut State, tx: &mut Tx| s.open_author(None, tx)),
        );
    }
    let heading = if e.existing.is_some() {
        "Edit workflow"
    } else {
        "New one-step workflow"
    };
    form = form.child(crate::reader::note(heading));
    if let Some((saving, _)) = &e.pending {
        let msg = if *saving {
            "Saving workflow…"
        } else {
            "Loading teams and people…"
        };
        form = form.child(text(msg).color(muted));
    }
    let field = |edit, key, label, i: u8| {
        input(edit, key, label).on_edit_opt(move |s: &mut State| {
            can_edit(s).then(|| match i {
                0 => &mut s.ed().name,
                1 => &mut s.ed().prompt,
                _ => &mut s.ed().schedule,
            })
        })
    };
    form = form
        .child(field(&e.name, "workflow-name", "Name", 0))
        .child(field(&e.prompt, "workflow-prompt", "Prompt", 1));
    if e.can_append() {
        form = form.child(
            button("workflow-append", "Add later step")
                .aria_off(locked || e.choices_failed)
                .on_press(|s: &mut State, tx: &mut Tx| {
                    if !can_edit(s) || s.ed().choices_failed || !s.ed().can_append() {
                        return;
                    }
                    let ed = s.ed();
                    let Some((_, id, _)) = ed.last_saved().cloned() else {
                        return;
                    };
                    let who = ed
                        .who
                        .as_ref()
                        .filter(|w| ed.is_eligible(w))
                        .cloned()
                        .or_else(|| {
                            ed.actors
                                .first()
                                .map(|(id, _, ai)| Actor::Member(*ai, id.clone()))
                        })
                        .unwrap_or_else(|| Actor::Program(PROGRAMS[0].into()));
                    let idx = ed.tail.len();
                    ed.tail.push(Spec {
                        team: ed.team.clone(),
                        name: ed.name.text.trim().into(),
                        prompt: String::new(),
                        trigger: 2,
                        schedule: String::new(),
                        who,
                        existing: None,
                        tail: vec![],
                        filter: Some(Filter {
                            step: Some(id),
                            state: Some("done".into()),
                        }),
                    });
                    ed.chain_prompts.push(TextEdit::new(""));
                    ed.schedules.push(TextEdit::default());
                    tx.focus(format!("workflow-chain-prompt-{idx}"), false);
                }),
        );
    }
    for (i, step) in e.tail.iter().enumerate() {
        for program in PROGRAMS {
            let actor = Actor::Program(program.into());
            form = form.child(pick(
                format!("chain-program-{i}-{program}"),
                &format!(
                    "Step {} program: {}{program}",
                    i + 2,
                    mark(step.who == actor)
                ),
                locked,
                move |ed| {
                    if let Some(s) = ed.tail.get_mut(i) {
                        s.who = actor.clone()
                    }
                },
            ));
        }
        if step.trigger == 3 {
            form = form.child(
                rune::text_input(&e.schedules[i], TextStyle::new(15., 400.))
                    .highlight()
                    .key(format!("chain-schedule-{i}"))
                    .label(format!("Step {} schedule (cron)", i + 2))
                    .on_edit_opt(move |s: &mut State| {
                        if !can_edit(s) {
                            return None;
                        }
                        s.ed().schedules.get_mut(i)
                    }),
            );
        }
        let after_step = step.filter.as_ref().is_some_and(|f| f.step.is_some());
        for (trigger, (label, _)) in TRIGGERS.iter().enumerate() {
            form = form.child(pick(
                format!("chain-trigger-{i}-{trigger}"),
                &format!(
                    "Step {}: {}{label}",
                    i + 2,
                    mark(step.trigger == trigger && !after_step)
                ),
                locked,
                move |ed| {
                    if let Some(s) = ed.tail.get_mut(i) {
                        if s.trigger != trigger {
                            s.filter = None;
                        } else if trigger == 2 {
                            set_dependency(&mut s.filter, None);
                        }
                        s.trigger = trigger;
                        s.schedule.clear();
                    }
                },
            ));
        }
        if matches!(step.trigger, 1 | 2) {
            for (state, label, want) in state_choices() {
                form = form.child(pick(
                    format!("chain-state-{i}-{state}"),
                    &format!(
                        "Step {}: {}{label}",
                        i + 2,
                        mark(same_state(&step.filter, &want))
                    ),
                    locked,
                    move |ed| {
                        if let Some(s) = ed.tail.get_mut(i) {
                            set_state(&mut s.filter, &want);
                        }
                    },
                ));
            }
        }
        for (id, name, ai) in &e.actors {
            let who = Actor::Member(*ai, id.clone());
            form = form.child(pick(
                format!("chain-who-{i}-{id}"),
                &format!("Step {} actor: {}{name}", i + 2, mark(step.who == who)),
                locked,
                move |ed| {
                    ed.tail[i].who = who.clone();
                },
            ));
        }
        if step.trigger == 2 {
            for (j, prior) in e
                .existing
                .iter()
                .chain(e.tail.iter().filter_map(|s| s.existing.as_ref()))
                .enumerate()
            {
                if j == i + 1 {
                    continue;
                }
                let id = prior.1.clone();
                let selected = step.filter.as_ref().and_then(|f| f.step.as_ref()) == Some(&id);
                form = form.child(pick(
                    format!("chain-after-{i}-{id}"),
                    &format!("{}After step {}", mark(selected), j + 1),
                    locked,
                    move |ed| {
                        if let Some(s) = ed.tail.get_mut(i) {
                            set_dependency(&mut s.filter, Some(id.clone()));
                        }
                    },
                ));
            }
        }
        if !e.step_referenced(i) {
            form = form.child(
                button(
                    format!("chain-remove-{i}"),
                    &format!("Remove step {}", i + 2),
                )
                .aria_off(locked)
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    if !can_edit(s) || i >= s.ed().tail.len() || s.ed().step_referenced(i) {
                        return;
                    }
                    let ed = s.ed();
                    ed.tail.remove(i);
                    ed.chain_prompts.remove(i);
                    ed.schedules.remove(i);
                    let target = if ed.can_append() {
                        "workflow-append"
                    } else {
                        "workflow-save"
                    };
                    tx.focus(target, false);
                }),
            );
        }
        form = form.child(
            rune::text_input(&e.chain_prompts[i], TextStyle::new(15., 400.))
                .highlight()
                .key(format!("workflow-chain-prompt-{i}"))
                .label(format!("Step {} prompt", i + 2))
                .on_edit_opt(move |s: &mut State| {
                    if !can_edit(s) {
                        return None;
                    }
                    s.ed().chain_prompts.get_mut(i)
                }),
        );
    }
    for (i, (label, _)) in TRIGGERS.iter().enumerate() {
        let lbl = format!(
            "{}{label}",
            mark(e.trigger == i && e.filter.as_ref().is_none_or(|f| f.step.is_none()))
        );
        form = form.child(pick(format!("trigger-{i}"), &lbl, locked, move |ed| {
            if ed.trigger != i {
                ed.filter = None;
            } else if i == 2 {
                set_dependency(&mut ed.filter, None);
            }
            ed.trigger = i
        }));
    }
    if e.trigger == 2 {
        for (i, step) in e.tail.iter().enumerate() {
            let Some((_, id, _)) = &step.existing else {
                continue;
            };
            let id = id.clone();
            let selected = e.filter.as_ref().and_then(|f| f.step.as_ref()) == Some(&id);
            form = form.child(pick(
                format!("author-after-{id}"),
                &format!("{}After step {}", mark(selected), i + 2),
                locked,
                move |ed| set_dependency(&mut ed.filter, Some(id.clone())),
            ));
        }
    }
    if matches!(e.trigger, 1 | 2) {
        for (state, label, want) in state_choices() {
            form = form.child(pick(
                format!("author-state-{state}"),
                &format!("{}{label}", mark(same_state(&e.filter, &want))),
                locked,
                move |ed| set_state(&mut ed.filter, &want),
            ));
        }
    }
    for program in PROGRAMS {
        let actor = Actor::Program(program.into());
        form = form.child(pick(
            format!("author-program-{program}"),
            &format!("Program: {}{program}", mark(e.who.as_ref() == Some(&actor))),
            locked,
            move |ed| ed.who = Some(actor.clone()),
        ));
    }
    if e.trigger == 3 {
        form = form.child(field(
            &e.schedule,
            "workflow-schedule",
            "Schedule (cron)",
            2,
        ));
    }
    if e.existing.is_some() {
        let tn = e
            .teams
            .iter()
            .find(|(id, _)| *id == e.team)
            .map_or(e.team.as_str(), |(_, n)| n.as_str());
        form = form.child(
            text(format!("Team: {tn}"))
                .key("author-team-readonly")
                .color(muted),
        );
    } else {
        for (id, name) in &e.teams {
            let (tid, lbl) = (id.clone(), format!("Team: {}{name}", mark(e.team == *id)));
            form = form.child(pick(format!("author-team-{id}"), &lbl, locked, move |ed| {
                if ed.existing.is_none() {
                    ed.team = tid.clone();
                }
            }));
        }
    }
    for (id, name, ai) in &e.actors {
        let who = Actor::Member(*ai, id.clone());
        let kind = if *ai { "Agent" } else { "Person" };
        let lbl = format!("{kind}: {}{name}", mark(e.who.as_ref() == Some(&who)));
        form = form.child(pick(format!("author-who-{id}"), &lbl, locked, move |ed| {
            ed.who = Some(who.clone())
        }));
    }
    let retry = e.uncertain && e.pending.is_none();
    form.child(
        accent(
            "workflow-save",
            if retry { "Try again" } else { "Save workflow" },
        )
        .aria_off(locked && !retry || e.choices_failed)
        .on_press(|s: &mut State| {
            let uncertain = s.ed().uncertain;
            if s.ed().pending.is_none() {
                s.ed().uncertain = false;
            }
            s.save_author();
            if s.ed().pending.is_none() {
                s.ed().uncertain = uncertain;
            }
        }),
    )
    .child(
        button("workflow-cancel", "Cancel")
            .aria_off(matches!(e.pending, Some((true, _))))
            .on_press(|s: &mut State, tx: &mut Tx| s.ed().close(tx)),
    )
}

fn dict(fields: Vec<(&str, Value)>) -> Value {
    Value::Object(fields.into_iter().map(|(k, v)| (k.into(), v)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Command;
    use crate::local::json;
    use rune::{Env, KeyEvent, Runtime};
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::mpsc::{self, Receiver},
        thread::{self, JoinHandle},
        time::Duration,
    };

    // Team choices only: nobody here can be picked as an actor.
    const TEAM_ONLY: &str = r#"[{"id":"u","name":"Ada","kind":"human","role":"member","status":"invited","teams":[{"id":"t","name":"Core"}]}]"#;

    struct Screen {
        rt: Runtime<State>,
        jobs: Receiver<Command>,
        session: Session,
        client: Client,
        server: JoinHandle<()>,
    }

    impl Screen {
        /// Serves `replies` in order: action, end of the expected request, data sent back.
        fn new(row: Option<&str>, replies: Vec<(&'static str, String, String)>) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let server = thread::spawn(move || {
                for (action, body, data) in replies {
                    let (mut stream, _) = listener.accept().unwrap();
                    stream
                        .set_read_timeout(Some(Duration::from_secs(2)))
                        .unwrap();
                    let (mut req, mut buf) = (String::new(), [0; 4096]);
                    while !req.ends_with(&body) {
                        let n = stream
                            .read(&mut buf)
                            .unwrap_or_else(|_| panic!("wanted {body}, got {req}"));
                        assert!(n > 0, "wanted {body}, got {req}");
                        req.push_str(std::str::from_utf8(&buf[..n]).unwrap());
                    }
                    assert!(
                        req.starts_with(&format!("POST /api/actions/{action} ")),
                        "{req}"
                    );
                    let reply = format!(r#"{{"ok":true,"data":{data}}}"#);
                    write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                        reply.len()
                    )
                    .unwrap();
                }
            });
            let session = Session {
                link: crate::local::Connection {
                    workspace: "ws".into(),
                    boot: "b".into(),
                    endpoint: crate::local::Endpoint::Local(port),
                    key: "secret".into(),
                },
                user: "u".into(),
            };
            let (commands, jobs) = mpsc::channel();
            let state = State {
                look: Default::default(),
                lost: false,
                navigation: Default::default(),
                messages: Default::default(),
                profile: Default::default(),
                status: Ok(session.clone()),
                notice: None,
                pending: false,
                name: Default::default(),
                company: Default::default(),
                commands: Some(commands),
                reader: Default::default(),
                find: Default::default(),
                conversation: Default::default(),
                tasks: Default::default(),
                you: Default::default(),
                composer: Default::default(),
                delivery: None,
                updates: None,
                live: None,
                sidebar: None,
                wake: None,
                pane: None,
                moment: None,
            };
            let mut screen = Self {
                rt: Runtime::new(state, crate::view, (720., 8000.), Env::new(false, 2.)),
                jobs,
                session,
                client: Client::with_config(
                    rune_http::ClientConfig::new().proxy(rune_http::ProxyConfig::None),
                ),
                server,
            };
            let rows = format!("[{}]", row.unwrap_or_default());
            screen.rt.update(|s, tx| {
                s.open_destination(Destination::Workflows, "workflows-refresh", tx);
                s.navigation.routines.pending = None;
                s.navigation.routines.rows = parse(&json(&rows).unwrap()).unwrap();
            });
            screen.rt.frame(1. / 60.);
            while screen.jobs.try_recv().is_ok() {}
            screen
        }
        fn label(&self, key: &str) -> Option<String> {
            self.rt
                .elements()
                .into_iter()
                .find(|e| !e.exiting && e.key.as_deref() == Some(key))
                .and_then(|e| e.label)
        }
        fn click(&mut self, key: &str) {
            // Rows slide to their new place after a change; a click needs their final position.
            self.rt.frame(1.);
            let [x, y, w, h] = self
                .rt
                .elements()
                .into_iter()
                .find(|e| !e.exiting && e.key.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("{key} is not on screen"))
                .rect;
            self.rt.pointer_down(x + w / 2., y + h / 2.);
            self.rt.pointer_up(x + w / 2., y + h / 2.);
            self.rt.frame(1. / 60.);
        }
        fn type_in(&mut self, key: &str, words: &str) {
            self.click(key);
            let ev = KeyEvent {
                key: Key::Text(words.into()),
                mods: rune::Mods::default(),
            };
            self.rt.key(ev.clone());
            self.rt.key_up(ev);
            self.rt.frame(1. / 60.);
        }
        fn load(&mut self) {
            let Command::Screen(_, job) = self
                .jobs
                .recv_timeout(Duration::from_secs(2))
                .expect("nothing was sent")
            else {
                panic!("wrong command")
            };
            job(&self.client, &self.session, &|| true);
            self.rt.update(|s, tx| {
                s.poll_routines(tx);
            });
            self.rt.frame(1. / 60.);
        }
        fn click_and_load(&mut self, key: &str) {
            self.click(key);
            self.load();
        }
    }

    #[test]
    fn clicked_programs_and_events_save_and_survive_reopening() {
        for (program, other) in [("claude", "codex"), ("codex", "claude")] {
            let first = format!(r#""who":{{"type":"program","program":"{program}"}},"prompt":"","#);
            let trigger = r#""event":"task.changed","filter":{"state":"done"}"#;
            let second = format!(
                r#"{{"who":{{"type":"program","program":"{other}"}},"prompt":"","event":"thread.message"}}"#
            );
            let created = format!(
                r#"{{"id":"w","teamId":"t","name":"Plan","paused":false,"steps":[{{{first}"id":"one",{trigger}}}]}}"#
            );
            let chained = format!(
                r#"{{"id":"w","teamId":"t","name":"Plan","paused":false,"steps":[{{{first}"id":"one",{trigger}}},{}]}}"#,
                second.replacen('{', r#"{"id":"two","#, 1)
            );
            let users = || ("search_users", "{}".to_owned(), TEAM_ONLY.to_owned());
            let mut ui = Screen::new(
                None,
                vec![
                    users(),
                    (
                        "edit_workflow",
                        format!(
                            r#"{{"add":[{{"name":"Plan","steps":[{{{first}{trigger}}}],"teamId":"t"}}]}}"#
                        ),
                        format!("[{created}]"),
                    ),
                    users(),
                    (
                        "edit_workflow",
                        format!(
                            r#"{{"change":[{{"name":"Plan","steps":[{{{first}"id":"one",{trigger}}},{second}],"id":"w"}}]}}"#
                        ),
                        format!("[{chained}]"),
                    ),
                    users(),
                ],
            );
            ui.click_and_load("workflow-new");
            ui.type_in("workflow-name", "Plan");
            for key in ["author-team-t", "trigger-2", "author-state-done"] {
                ui.click(key);
            }
            ui.click(&format!("author-program-{program}"));
            ui.click_and_load("workflow-save");

            ui.click_and_load("workflow-edit-w");
            assert_eq!(
                ui.label(&format!("author-program-{program}")),
                Some(format!("Program: ✓ {program}"))
            );
            assert_eq!(
                ui.label("author-state-done").as_deref(),
                Some("✓ Task is done")
            );
            ui.click("workflow-append");
            ui.click("chain-trigger-0-5");
            ui.click(&format!("chain-program-0-{other}"));
            ui.click_and_load("workflow-save");

            ui.click_and_load("workflow-edit-w");
            assert_eq!(
                ui.label("chain-trigger-0-5").as_deref(),
                Some("Step 2: ✓ Message posted")
            );
            assert_eq!(
                ui.label(&format!("chain-program-0-{other}")),
                Some(format!("Step 2 program: ✓ {other}"))
            );
            ui.server.join().unwrap();
        }
    }

    #[test]
    fn later_step_shows_and_changes_its_own_task_state() {
        let row = |state: &str| {
            format!(
                r#"{{"id":"w","teamId":"t","name":"Plan","paused":false,"steps":[{{"who":{{"type":"program","program":"claude"}},"prompt":"Do","id":"one"}},{{"who":{{"type":"program","program":"codex"}},"prompt":"Check","id":"two","event":"task.changed","filter":{{"state":"{state}"}}}}]}}"#
            )
        };
        let steps = row("review");
        let steps = &steps[steps.find(r#""steps""#).unwrap()..steps.len() - 1];
        let mut ui = Screen::new(
            Some(&row("done")),
            vec![
                ("search_users", "{}".into(), TEAM_ONLY.into()),
                (
                    "edit_workflow",
                    format!(r#"{{"change":[{{"name":"Plan",{steps},"id":"w"}}]}}"#),
                    format!("[{}]", row("review")),
                ),
            ],
        );
        ui.click_and_load("workflow-edit-w");
        assert_eq!(
            ui.label("chain-trigger-0-2").as_deref(),
            Some("Step 2: ✓ Task changed")
        );
        assert_eq!(
            ui.label("chain-state-0-done").as_deref(),
            Some("Step 2: ✓ Task is done")
        );
        ui.click("chain-state-0-review");
        ui.click_and_load("workflow-save");
        ui.server.join().unwrap();
    }

    #[test]
    fn ship_a_change_preserves_loop_and_protects_referenced_step() {
        let raw = r#"{"id":"w","teamId":"t","name":"Ship","paused":false,"steps":[{"id":"build","who":{"type":"program","program":"claude"},"event":"task.changed","filter":{"step":"check","state":"killed"},"prompt":"Build"},{"id":"check","who":{"type":"program","program":"codex"},"event":"task.changed","filter":{"step":"build","state":"done"},"prompt":"Review"}]}"#;
        let row = json(raw).unwrap();
        let spec = parse_editable(&row).unwrap();
        assert!(spec.confirms(&row));
        let mut ui = Screen::new(
            Some(raw),
            vec![("search_users", "{}".into(), TEAM_ONLY.into())],
        );
        ui.click_and_load("workflow-edit-w");
        assert!(ui.label("chain-remove-0").is_none());
        assert!(ui.label("author-after-check").unwrap().contains("✓"));
        ui.click("author-state-review");
        let spec = ui.rt.state.navigation.routines.editor.spec().unwrap();
        let filter = spec.filter.unwrap();
        assert_eq!(filter.step.as_deref(), Some("check"));
        assert_eq!(filter.state.as_deref(), Some("review"));
        ui.server.join().unwrap();
    }

    #[test]
    fn dropping_a_step_dependency_keeps_the_task_state() {
        let raw = r#"{"id":"w","teamId":"t","name":"Ship","paused":false,"steps":[{"id":"build","who":{"type":"program","program":"claude"},"event":"task.changed","filter":{"step":"check","state":"killed"},"prompt":"Build"},{"id":"check","who":{"type":"program","program":"codex"},"event":"task.changed","filter":{"step":"build","state":"done"},"prompt":"Review"}]}"#;
        let mut ui = Screen::new(
            Some(raw),
            vec![("search_users", "{}".into(), TEAM_ONLY.into())],
        );
        ui.click_and_load("workflow-edit-w");
        ui.click("trigger-2");
        ui.click("chain-trigger-0-2");
        let spec = ui.rt.state.navigation.routines.editor.spec().unwrap();
        let only = |state: &str| {
            Some(Filter {
                step: None,
                state: Some(state.into()),
            })
        };
        assert_eq!(spec.filter, only("killed"));
        assert_eq!(spec.tail[0].filter, only("done"));
        ui.server.join().unwrap();
    }

    #[test]
    fn later_schedules_stay_with_their_steps_through_edits_and_removal() {
        let raw = r#"{"id":"w","teamId":"t","name":"Plan","paused":false,"steps":[{"id":"one","who":{"type":"program","program":"claude"},"prompt":"A"},{"id":"two","who":{"type":"program","program":"codex"},"prompt":"B","schedule":"0 9 * * 1"},{"id":"three","who":{"type":"program","program":"codex"},"prompt":"C","schedule":"0 9 * * 2"},{"id":"four","who":{"type":"program","program":"claude"},"prompt":"D","schedule":"0 9 * * 3"}]}"#;
        let steps = r#""steps":[{"who":{"type":"program","program":"claude"},"prompt":"A","id":"one"},{"who":{"type":"program","program":"codex"},"prompt":"C","id":"three","schedule":"0 9 * * 2,5"},{"who":{"type":"program","program":"claude"},"prompt":"D","id":"four","event":"document.changed"}]"#;
        let mut ui = Screen::new(
            Some(raw),
            vec![
                ("search_users", "{}".into(), TEAM_ONLY.into()),
                (
                    "edit_workflow",
                    format!(r#"{{"change":[{{"name":"Plan",{steps},"id":"w"}}]}}"#),
                    format!(r#"[{{"id":"w","teamId":"t","name":"Plan","paused":false,{steps}}}]"#),
                ),
            ],
        );
        ui.click_and_load("workflow-edit-w");
        ui.rt.update(|s, _| {
            s.ed().schedules[1] = TextEdit::new("0 9 * * 2,5");
        });
        ui.click("chain-remove-0");
        ui.click("chain-trigger-1-8");
        ui.click_and_load("workflow-save");
        let editor = &ui.rt.state.navigation.routines.editor;
        assert!(!editor.open && !editor.uncertain);
        ui.server.join().unwrap();
    }

    #[test]
    fn later_schedule_is_shown_and_added_step_works_without_people() {
        let row = r#"{"id":"w","teamId":"t","name":"Plan","paused":false,"steps":[{"id":"one","who":{"type":"agent","agentId":"gone"},"prompt":"Do"},{"id":"two","who":{"type":"program","program":"codex"},"prompt":"Check","schedule":"0 9 * * 1"}]}"#;
        let mut ui = Screen::new(
            Some(row),
            vec![("search_users", "{}".into(), TEAM_ONLY.into())],
        );
        ui.click_and_load("workflow-edit-w");
        assert!(
            ui.rt
                .elements()
                .iter()
                .any(|e| e.key.as_deref() == Some("chain-schedule-0"))
        );
        ui.click("chain-trigger-0-0");
        ui.click("chain-trigger-0-3");
        assert!(ui.label("chain-trigger-0-3").unwrap().contains("✓"));
        ui.click("workflow-append");
        assert_eq!(
            ui.label("chain-program-1-claude").as_deref(),
            Some("Step 3 program: ✓ claude")
        );
        ui.server.join().unwrap();
    }

    #[test]
    fn refuses_a_step_filter_on_task_created() {
        let row = r#"{"id":"w","teamId":"t","name":"A","paused":false,"steps":[{"id":"s1","who":{"type":"program","program":"claude"},"prompt":""},{"id":"s2","who":{"type":"program","program":"codex"},"prompt":"","event":"task.changed","filter":{"step":"s1"}}]}"#;
        assert!(editable(&json(row).unwrap()));
        let created = row.replace("task.changed", "task.created");
        assert!(!editable(&json(&created).unwrap()));
    }

    #[test]
    fn programs_and_independent_events_roundtrip() {
        for program in ["claude", "codex"] {
            for event in [
                "thread.message",
                "thread.created",
                "thread.changed",
                "document.changed",
                "document.created",
                "user.changed",
                "user.created",
            ] {
                let raw = format!(
                    r#"{{"id":"w","teamId":"t","name":"Plan","paused":false,"steps":[{{"id":"one","who":{{"type":"program","program":"{program}"}},"prompt":"Do","event":"task.changed","filter":{{"state":"done"}}}},{{"id":"two","who":{{"type":"program","program":"{program}"}},"prompt":"Check","event":"{event}"}}]}}"#
                );
                let row = json(&raw).unwrap();
                let spec = parse_editable(&row).unwrap();
                assert!(spec.confirms(&row));
                let payload = spec.payload();
                let mut saved = row.clone();
                let outgoing = payload.get("change").unwrap().as_array().unwrap()[0]
                    .get("steps")
                    .unwrap();
                saved
                    .as_object_mut()
                    .unwrap()
                    .iter_mut()
                    .find(|(k, _)| k == "steps")
                    .unwrap()
                    .1 = outgoing.clone();
                assert_eq!(parse_editable(&saved).unwrap(), spec);
                assert!(!editable(&json(&raw.replace("state", "objectId")).unwrap()));
            }
        }
    }

    #[test]
    fn appended_step_confirmation_accepts_server_id_but_checks_actor() {
        let row = json(r#"{"id":"w","teamId":"t","name":"Chain","paused":false,"steps":[{"id":"first","who":{"type":"person","userId":"u"},"prompt":"Build"},{"id":"second","who":{"type":"person","userId":"u"},"prompt":"Build","event":"task.changed","filter":{"step":"first","state":"done"}}]}"#).unwrap();
        let mut spec = parse_editable(&row).unwrap();
        spec.tail[0].existing = None;
        let payload = spec.payload();
        let steps = payload.get("change").unwrap().as_array().unwrap()[0]
            .get("steps")
            .unwrap()
            .as_array()
            .unwrap();
        assert_eq!(string(&steps[0], "id"), Some("first"));
        assert!(steps[1].get("id").is_none());
        assert!(spec.confirms(&row));
        spec.tail[0].who = Actor::Member(true, "other".into());
        assert!(!spec.confirms(&row));
    }

    #[test]
    fn chain_rename_filter_key_order_and_task_states() {
        let rev = json(r#"{"id":"w","teamId":"t","name":"Renamed","paused":false,"steps":[{"id":"first","who":{"type":"person","userId":"u"},"prompt":"Build","event":null,"filter":null,"schedule":null},{"id":"second","who":{"type":"agent","agentId":"a"},"prompt":"Review","event":"task.changed","filter":{"state":"review","step":"first"},"schedule":null}]}"#).unwrap();
        let old = json(r#"{"id":"w","teamId":"t","name":"Old","paused":false,"steps":[{"id":"first","who":{"type":"person","userId":"u"},"prompt":"Build","event":null,"filter":null,"schedule":null},{"id":"second","who":{"type":"agent","agentId":"a"},"prompt":"Review","event":"task.changed","filter":{"step":"first","state":"review"},"schedule":null}]}"#).unwrap();
        let mut from_old = parse_editable(&old).unwrap();
        from_old.name = "Renamed".into();
        assert!(from_old.confirms(&rev));
        for bad in [
            r#"{"id":"w","teamId":"t","name":"A","paused":false,"steps":[{"id":"s1","who":{"type":"person","userId":"u"},"prompt":""},{"id":"s2","who":{"type":"person","userId":"u"},"prompt":"","event":"task.changed","filter":{"step":"s1","state":"open"}}]}"#,
            r#"{"id":"w","teamId":"t","name":"A","paused":false,"steps":[{"id":"s1","who":{"type":"person","userId":"u"},"prompt":""},{"id":"s2","who":{"type":"person","userId":"u"},"prompt":"","event":"task.changed","filter":{"step":"s1","state":"active"}}]}"#,
            r#"{"id":"w","teamId":"t","name":"A","paused":false,"steps":[{"id":"s1","who":{"type":"person","userId":"u"},"prompt":""},{"id":"s2","who":{"type":"person","userId":"u"},"prompt":"","event":"task.changed","filter":{"step":"s1","objectId":"t1"}}]}"#,
            r#"{"id":"w","teamId":"t","name":"A","paused":false,"steps":[{"id":"s1","who":{"type":"person","userId":"u"},"prompt":""},{"id":"s2","who":{"type":"person","userId":"u"},"prompt":"","event":"task.changed","filter":{"step":"s2","state":"done"}}]}"#,
        ] {
            assert!(!editable(&json(bad).unwrap()), "{bad}");
        }
    }

    #[test]
    fn chain_save_keeps_ids_and_filters_and_rejects_changed_tail() {
        let row = json(r#"{"id":"w","teamId":"t","name":"Chain","paused":false,"steps":[{"id":"first","who":{"type":"person","userId":"u"},"prompt":"Build","event":null,"filter":null,"schedule":null},{"id":"second","who":{"type":"agent","agentId":"a"},"prompt":"Review","event":"task.changed","filter":{"step":"first","state":"done"},"schedule":null}]}"#).unwrap();
        let spec = parse_editable(&row).unwrap();
        assert!(spec.confirms(&row));
        let payload = spec.payload();
        let steps = payload.get("change").unwrap().as_array().unwrap()[0]
            .get("steps")
            .unwrap()
            .as_array()
            .unwrap();
        assert_eq!(string(&steps[0], "id"), Some("first"));
        assert_eq!(string(&steps[1], "id"), Some("second"));
        assert_eq!(
            string(steps[1].get("filter").unwrap(), "step"),
            Some("first")
        );
        let mut changed = spec.clone();
        changed.tail[0].prompt = "Wrong".into();
        assert!(!changed.confirms(&row));
    }

    #[test]
    fn refuses_complex_and_requires_exact_saved_result() {
        let base = json(r#"{"id":"w","teamId":"t","name":"Wanted","paused":false,"steps":[{"id":"s","who":{"userId":"u","type":"person"},"prompt":"Hi","event":null,"schedule":null,"filter":null}]}"#).unwrap();
        let spec = Spec {
            tail: vec![],
            filter: None,
            team: "t".into(),
            name: "Wanted".into(),
            prompt: "Hi".into(),
            trigger: 0,
            schedule: String::new(),
            who: Actor::Member(false, "u".into()),
            existing: Some(("w".into(), "s".into(), false)),
        };
        assert!(spec.confirms(&base));
        for bad in [
            r#"{"id":"w","teamId":"t","name":"Other","paused":false,"steps":[{"id":"s","who":{"type":"person","userId":"u"},"prompt":"Hi","event":null,"schedule":null,"filter":null}]}"#,
            r#"{"id":"w","teamId":"t","name":"Wanted","paused":true,"steps":[{"id":"s","who":{"type":"person","userId":"u"},"prompt":"Hi","event":null,"schedule":null,"filter":null}]}"#,
        ] {
            assert!(!spec.confirms(&json(bad).unwrap()));
        }
        for complex in [
            r#"{"id":"w","teamId":"t","name":"A","paused":false,"steps":[{},{}]}"#,
            r#"{"id":"w","teamId":"t","name":"A","paused":false,"steps":[]}"#,
            r#"{"id":"w","teamId":"t","name":"A","paused":false,"steps":[{"id":"","who":{"type":"person","userId":"u"},"prompt":"Hi","event":null,"filter":null,"schedule":null}]}"#,
        ] {
            assert!(!editable(&json(complex).unwrap()), "{complex}");
        }
        let users = json(r#"[{"id":"u-me","name":"Ada","kind":"human","role":"founder","status":"active","teams":[{"id":"t1","name":"Core"}]},{"id":"u-other","name":"Ben","kind":"human","role":"member","status":"active","teams":[{"id":"t2","name":"Secret"}]},{"id":"a-ok","name":"Mira","kind":"ai","role":"agent","status":"idle","teams":[{"id":"t1","name":"Core"}]},{"id":"a-off","name":"Sleepy","kind":"ai","role":"agent","status":"inactive","teams":[{"id":"t1","name":"Core"}]},{"id":"a-ret","name":"Old","kind":"ai","role":"agent","status":"retired","teams":[{"id":"t1","name":"Core"}]},{"id":"a-sys","name":"System","kind":"ai","role":"system","status":"active","teams":[]},{"id":"a-run","name":"Run","kind":"ai","role":"agent","status":"active","run":true,"teams":[]}]"#).unwrap();
        let (teams, actors) = parse_choices(&users, "u-me").unwrap();
        assert_eq!(teams, vec![("t1".into(), "Core".into())]);
        assert_eq!(
            actors.iter().map(|a| a.0.as_str()).collect::<Vec<_>>(),
            vec!["u-me", "u-other", "a-ok"]
        );
    }
}
