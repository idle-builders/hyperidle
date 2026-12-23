use super::*;
use rune::TextEdit;

const CHOICES_ERR: &str = "Teams and people unavailable. Close and reopen to try again.";
const UNKNOWN: &str = "Outcome unknown. Refresh workflows before saving again.";
const TRIGGERS: [&str; 4] = ["Manual", "Task created", "Task changed", "Schedule"];

type Teams = Vec<(String, String)>;
type Actors = Vec<(String, String, bool)>;

fn id_of<'a>(v: &'a Value, f: &str) -> Option<&'a str> {
    string(v, f).filter(|s| !s.trim().is_empty())
}

fn parse_who(v: &Value) -> Option<(bool, String)> {
    (v.as_object()?.len() == 2).then_some(())?;
    match string(v, "type") {
        Some("person") => Some((false, id_of(v, "userId")?.into())),
        Some("agent") => Some((true, id_of(v, "agentId")?.into())),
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
    who: (bool, String),
    existing: Option<(String, String, bool)>,
}

fn parse_editable(row: &Value) -> Option<Spec> {
    let [step] = row.get("steps")?.as_array()? else {
        return None;
    };
    if step.get("filter").is_some_and(|v| !v.is_null()) {
        return None;
    }
    let ev = step.get("event").filter(|v| !v.is_null());
    let sc = step.get("schedule").filter(|v| !v.is_null());
    let (trigger, schedule) = match (ev, sc) {
        (Some(v), None) if v.as_str() == Some("task.created") => (1, String::new()),
        (Some(v), None) if v.as_str() == Some("task.changed") => (2, String::new()),
        (None, Some(v)) => (3, v.as_str()?.trim().to_owned()),
        (None, None) => (0, String::new()),
        _ => return None,
    };
    if trigger == 3 && schedule.is_empty() {
        return None;
    }
    Some(Spec {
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
    fn payload(&self) -> Value {
        let (t, k) = if self.who.0 {
            ("agent", "agentId")
        } else {
            ("person", "userId")
        };
        let mut step = vec![
            (
                "who",
                object([("type", t.into()), (k, self.who.1.as_str().into())]),
            ),
            ("prompt", self.prompt.as_str().into()),
        ];
        if let Some((_, sid, _)) = &self.existing {
            step.push(("id", sid.as_str().into()));
        }
        match self.trigger {
            1 => step.push(("event", "task.created".into())),
            2 => step.push(("event", "task.changed".into())),
            3 => step.push(("schedule", self.schedule.as_str().into())),
            _ => {}
        }
        let mut row = vec![
            ("name", self.name.as_str().into()),
            ("steps", Value::Array(vec![dict(step)])),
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

    fn confirms(&self, row: &Value) -> bool {
        let Some(g) = parse_editable(row) else {
            return false;
        };
        let paused = self.existing.as_ref().is_some_and(|e| e.2);
        g.name == self.name
            && g.team == self.team
            && g.who == self.who
            && g.prompt == self.prompt
            && g.trigger == self.trigger
            && g.schedule == self.schedule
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
            (false, Some("human"), s) if s != Some("retired") => false,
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
struct AuthorRequest(Option<Spec>);

impl Request for AuthorRequest {
    type Output = Out;
    fn run(self, client: &Client, session: &Session) -> navigation::Result<Out> {
        let Some(spec) = self.0 else {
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
        let d = post(
            client,
            &session.link,
            "/api/actions/edit_workflow",
            spec.payload(),
        )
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
    pub(super) open: bool,
    pub(super) uncertain: bool,
    name: TextEdit,
    prompt: TextEdit,
    schedule: TextEdit,
    trigger: usize,
    team: String,
    who: Option<(bool, String)>,
    existing: Option<(String, String, bool)>,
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
            && [&self.name, &self.prompt, &self.schedule]
                .iter()
                .any(|f| f.preedit().is_some())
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
        Some(Spec {
            team: self.team.clone(),
            name: name.into(),
            prompt: self.prompt.text.clone(),
            trigger: self.trigger,
            schedule: sched.into(),
            who: self.who.clone()?,
            existing: self.existing.clone(),
        })
    }
}

fn can_edit(s: &State) -> bool {
    let p = &s.navigation.routines;
    p.pending.is_none() && !p.editor.pending() && !p.editor.uncertain
}

impl State {
    fn ed(&mut self) -> &mut Editor {
        &mut self.navigation.routines.editor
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
        if let (Ok(s), Some(c)) = (&self.status, &self.commands)
            && let Some(p) = navigation::dispatch(c, s, AuthorRequest(Some(spec)))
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
                p.notice = None;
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
        .aria_disabled(disabled)
        .on_press(move |s: &mut State| {
            if can_edit(s) {
                f(s.ed());
            }
        })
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
                .aria_disabled(locked)
                .on_press(|s: &mut State, tx: &mut Tx| s.open_author(None, tx)),
        );
    }
    let heading = if e.existing.is_some() {
        "Edit one-step workflow"
    } else {
        "New one-step workflow"
    };
    form = form.child(text(heading));
    if let Some((saving, _)) = &e.pending {
        let msg = if *saving {
            "Saving workflow…"
        } else {
            "Loading teams and people…"
        };
        form = form.child(text(msg).color(muted));
    }
    let field = |edit, key, label, i: u8| {
        crate::field(edit, key, label).on_edit_opt(move |s: &mut State| {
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
    for (i, label) in TRIGGERS.iter().enumerate() {
        let lbl = format!("{}{label}", mark(e.trigger == i));
        form = form.child(pick(format!("trigger-{i}"), &lbl, locked, move |ed| {
            ed.trigger = i
        }));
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
        let who = (*ai, id.clone());
        let kind = if *ai { "Agent" } else { "Person" };
        let lbl = format!("{kind}: {}{name}", mark(e.who.as_ref() == Some(&who)));
        form = form.child(pick(format!("author-who-{id}"), &lbl, locked, move |ed| {
            ed.who = Some(who.clone())
        }));
    }
    form.child(
        button("workflow-save", "Save workflow")
            .aria_disabled(locked || e.choices_failed)
            .on_press(State::save_author),
    )
    .child(
        button("workflow-cancel", "Cancel")
            .aria_disabled(matches!(e.pending, Some((true, _))))
            .on_press(|s: &mut State, tx: &mut Tx| s.ed().close(tx)),
    )
}

fn dict(fields: Vec<(&str, Value)>) -> Value {
    Value::Object(fields.into_iter().map(|(k, v)| (k.into(), v)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local::json;

    #[test]
    fn refuses_complex_and_requires_exact_saved_result() {
        let base = json(r#"{"id":"w","teamId":"t","name":"Wanted","paused":false,"steps":[{"id":"s","who":{"userId":"u","type":"person"},"prompt":"Hi","event":null,"schedule":null,"filter":null}]}"#).unwrap();
        let spec = Spec {
            team: "t".into(),
            name: "Wanted".into(),
            prompt: "Hi".into(),
            trigger: 0,
            schedule: String::new(),
            who: (false, "u".into()),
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
            r#"{"id":"w","teamId":"t","name":"A","paused":false,"steps":[{"id":"s","who":{"type":"person","userId":"u"},"prompt":"Hi","event":"task.created","filter":{"state":"done"},"schedule":null}]}"#,
            r#"{"id":"w","teamId":"t","name":"A","paused":false,"steps":[{"id":"s","who":{"type":"person","userId":"u"},"prompt":"Hi","event":"thread.message","filter":null,"schedule":null}]}"#,
            r#"{"id":"w","teamId":"t","name":"A","paused":false,"steps":[{"id":"s","who":{"type":"program","program":"claude"},"prompt":"Hi","event":null,"filter":null,"schedule":null}]}"#,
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
