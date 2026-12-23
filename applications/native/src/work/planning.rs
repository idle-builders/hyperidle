use super::*;

const UNCERTAIN: &str = "Save not confirmed. Reload work before trying again.";
const STALE: &str = "This task changed since you opened it. Reload work before trying again.";
const REJECTED: &str = "Workspace declined these changes. Check the parent or dependencies.";

#[derive(Default)]
pub(super) struct Draft {
    id: Option<String>,
    version: Option<String>,
    parent: Option<String>,
    current_parent: Option<String>,
    parent_change: Option<Option<String>>,
    team: String,
    html: bool,
    pub(super) title: TextEdit,
    initial_brief: String,
    brief: TextEdit,
    initial_deps: Vec<String>,
    dependencies: Option<Vec<String>>,
    confirmed: bool,
    sent: bool,
    pending: Option<Pending<SaveOutcome>>,
    notice: Option<&'static str>,
}

type SaveOutcome = (bool, &'static str);

impl Draft {
    pub(super) fn is_locked(&self) -> bool {
        self.sent || self.pending.is_some()
    }

    fn body(&self) -> Option<Value> {
        let mut fields = vec![("title", non_empty(&self.title.text)?.into())];
        if let Some(id) = &self.id {
            fields.push(("id", id.as_str().into()));
            if let Some(v) = &self.version {
                fields.push(("version", v.as_str().into()));
            }
            if let Some(p) = &self.parent_change {
                fields.push((
                    "parentTaskId",
                    p.as_deref().map_or(Value::Null, Value::from),
                ));
            }
        } else {
            fields.push(("teamId", non_empty(&self.team)?.into()));
            if let Some(p) = &self.parent {
                fields.push(("parentTaskId", p.as_str().into()));
            }
        }
        let edit = self.id.is_some();
        if !self.html
            && (edit && self.brief.text != self.initial_brief
                || !edit && !self.brief.text.trim().is_empty())
        {
            fields.push((
                "description",
                non_empty(&self.brief.text).map_or(Value::Null, Value::from),
            ));
            fields.push(("descriptionFormat", "markdown".into()));
        }
        if let Some(deps) = &self.dependencies
            && (edit && deps != &self.initial_deps || !edit && !deps.is_empty())
        {
            fields.push((
                "dependencies",
                Value::Array(deps.iter().map(|id| id.as_str().into()).collect()),
            ));
        }
        Some(Value::Object(
            fields.into_iter().map(|(k, v)| (k.into(), v)).collect(),
        ))
    }
}

struct Save(Value);

impl Request for Save {
    type Output = SaveOutcome;

    fn run(self, client: &Client, session: &Session) -> navigation::Result<SaveOutcome> {
        let expected = string(&self.0, "id").map(str::to_owned);
        let data = match action(client, &session.link, "edit_task", self.0) {
            Ok(data) => data,
            Err(ApiError::Access) => return Ok((true, ACCESS_DENIED)),
            Err(ApiError::Denied) => return Ok((true, ITEM_UNAVAILABLE)),
            Err(ApiError::Stale) => return Ok((true, STALE)),
            Err(ApiError::Refused) => return Ok((false, REJECTED)),
            Err(ApiError::Unavailable | ApiError::Invalid) => return Ok((true, UNCERTAIN)),
        };
        let valid = data
            .get("task")
            .and_then(|task| string(task, "id"))
            .filter(|id| !id.trim().is_empty())
            .is_some_and(|id| {
                expected.as_deref().is_none_or(|e| e == id)
                    && TaskDetail::parse(&data, id).is_some()
            });
        Ok((
            true,
            if valid {
                "Saved. Reload work to see changes."
            } else {
                UNCERTAIN
            },
        ))
    }
}

fn with_draft(s: &mut State, f: impl FnOnce(&mut Draft)) {
    if let Some(d) = &mut s.navigation.work.planning {
        f(d);
    }
}

fn collect_parts<'a>(parts: &'a [PartNode], out: &mut Vec<&'a TaskSummary>) {
    for part in parts {
        out.push(&part.task);
        collect_parts(&part.children, out);
    }
}

fn lookup_title<'a>(p: &'a Panel, id: &str) -> Option<&'a str> {
    p.detail
        .as_ref()
        .and_then(|d| {
            (d.task.id == id)
                .then_some(d.task.title.as_str())
                .or_else(|| known_title(p, d, id))
        })
        .or_else(|| p.rows.iter().find(|t| t.id == id).map(|t| t.title.as_str()))
}

pub(super) fn on_escape(state: &mut State) -> Option<bool> {
    let d = state.navigation.work.planning.as_mut()?;
    if d.title.preedit().is_some() || d.brief.preedit().is_some() {
        return Some(false);
    }
    if !d.is_locked() {
        if d.confirmed {
            d.confirmed = false;
        } else {
            state.navigation.work.planning = None;
        }
    }
    Some(true)
}

impl State {
    pub(super) fn plan_task(&mut self, part: bool) {
        let p = &mut self.navigation.work;
        if p.planning.as_ref().is_some_and(Draft::is_locked) {
            return;
        }
        let detail = p.detail.as_ref();
        let mut draft = Draft {
            dependencies: Some(Vec::new()),
            ..Default::default()
        };
        if let Some(task) = detail {
            draft.team = task.task.team_id.clone();
            if part {
                draft.parent = Some(task.task.id.clone());
            } else {
                let brief = task.description.as_deref().unwrap_or("");
                draft.id = Some(task.task.id.clone());
                draft.version = task.updated_at.clone();
                draft.current_parent = task.ancestors.last().map(|a| a.id.clone());
                draft.title = TextEdit::new(&task.task.title);
                draft.html = task.description_html;
                draft.initial_brief = brief.to_owned();
                draft.brief = TextEdit::new(brief);
                draft.initial_deps = task.dependencies.clone();
                draft.dependencies = Some(task.dependencies.clone());
            }
        } else if let Some(team) = &p.team {
            draft.team = team.clone();
        } else if p.teams.len() == 1 {
            draft.team = p.teams[0].id.clone();
        }
        p.planning = Some(draft);
    }

    pub(super) fn save_plan(&mut self) {
        if !self.navigation.same_session(&self.status) {
            self.suspend_screens();
            return;
        }
        let Some(d) = &mut self.navigation.work.planning else {
            return;
        };
        if d.is_locked() || d.title.preedit().is_some() || d.brief.preedit().is_some() {
            return;
        }
        let Some(body) = d.body() else {
            d.notice = Some("Choose a team and enter a title.");
            return;
        };
        if !d.confirmed {
            d.notice = None;
            d.confirmed = true;
            return;
        }
        d.sent = true;
        if let (Ok(session), Some(commands)) = (&self.status, &self.commands) {
            d.pending = navigation::dispatch(commands, session, Save(body));
        }
        d.notice = Some(if d.pending.is_some() {
            "Saving…"
        } else {
            UNCERTAIN
        });
    }
}

pub(super) fn poll(state: &mut State) -> bool {
    let Some(d) = &mut state.navigation.work.planning else {
        return false;
    };
    let Some(result) = Pending::poll(&mut d.pending, UNCERTAIN) else {
        return false;
    };
    match result {
        Ok((true, message)) => d.notice = Some(message),
        Ok((false, message)) => {
            d.sent = false;
            d.confirmed = false;
            d.notice = Some(message);
        }
        Err(_) => d.notice = Some(UNCERTAIN),
    }
    true
}

pub(super) fn view(state: &State, page: El) -> El {
    let p = &state.navigation.work;
    let Some(d) = &p.planning else {
        if p.pending.is_some() {
            return page;
        }
        return if p.detail.is_some() {
            page.child(
                button("plan-edit", "Edit task").on_press(|s: &mut State| s.plan_task(false)),
            )
            .child(button("plan-part", "Add part").on_press(|s: &mut State| s.plan_task(true)))
        } else if p.selected.is_none() {
            page.child(button("plan-new", "New task").on_press(|s: &mut State| s.plan_task(false)))
        } else {
            page
        };
    };
    let mut form = col().gap(8.).w_full().child(heading(if d.id.is_some() {
        "Edit task"
    } else if d.parent.is_some() {
        "Add part"
    } else {
        "New task"
    }));
    if let Some(message) = d.notice {
        form = form.child(muted(message));
    }
    let wrap = |c: El| {
        page.child(
            col()
                .grow(1.)
                .shrink()
                .w_full()
                .scroll(ScrollSpec::default())
                .child(c),
        )
    };
    if d.sent {
        if d.pending.is_none() {
            form = form.child(
                button("plan-reload", "Reload work").on_press(|s: &mut State| {
                    s.navigation.work.planning = None;
                    s.search_work();
                }),
            );
        }
        return wrap(form);
    }
    if d.confirmed {
        if let Some(team) = p.teams.iter().find(|t| t.id == d.team) {
            form = form.child(line("Team", &team.name));
        }
        form = form.child(line("Title", &d.title.text));
        if let Some(parent) = &d.parent_change {
            form = form.child(line(
                "Parent",
                parent
                    .as_deref()
                    .map_or("Top-level task", |id| lookup_title(p, id).unwrap_or(id)),
            ));
        } else if let Some(pid) = &d.parent {
            form = form.child(line("Parent", lookup_title(p, pid).unwrap_or(pid)));
        }
        form = form.child(if d.html {
            muted("HTML brief preserved. Edit in browser.")
        } else {
            line("Brief", &d.brief.text)
        });
        if let Some(deps) = &d.dependencies {
            if deps.is_empty() && !d.initial_deps.is_empty() {
                form = form.child(line("Dependencies", "None"));
            }
            for id in deps {
                form = form.child(line(
                    "Depends on",
                    lookup_title(p, id).unwrap_or("Existing dependency"),
                ));
            }
        }
        form = form.child(button("plan-confirm", "Confirm save").on_press(State::save_plan));
    } else {
        for team in &p.teams {
            let id = team.id.clone();
            if d.id.is_some() || d.parent.is_some() {
                if d.team == id {
                    form = form.child(line("Team", &team.name));
                }
            } else {
                form = form.child(
                    filter_button(format!("plan-team-{id}"), &team.name, d.team == id)
                        .on_press(move |s: &mut State| with_draft(s, |d| d.team = id.clone())),
                );
            }
        }
        form = form.child(
            field(&d.title, "plan-title", "Title")
                .on_edit(|s: &mut State| &mut s.navigation.work.planning.as_mut().unwrap().title),
        );
        form = form.child(if d.html {
            muted("HTML brief preserved. Edit in browser.")
        } else {
            field(&d.brief, "plan-brief", "Brief")
                .on_edit(|s: &mut State| &mut s.navigation.work.planning.as_mut().unwrap().brief)
        });
        let mut parts = Vec::new();
        if let Some(detail) = &p.detail {
            collect_parts(&detail.children, &mut parts);
        }
        if d.id.is_some() {
            form = form.child(heading("Move task"));
            if d.current_parent.is_some() {
                form = form.child(
                    button("plan-detach", "Make top-level task")
                        .on_press(|s: &mut State| with_draft(s, |d| d.parent_change = Some(None))),
                );
            }
            let mut seen = HashSet::new();
            for task in p.detail.iter().flat_map(|dt| &dt.ancestors).chain(&p.rows) {
                if Some(&task.id) == d.id.as_ref()
                    || Some(&task.id) == d.current_parent.as_ref()
                    || task.team_id != d.team
                    || parts.iter().any(|p| p.id == task.id)
                    || !seen.insert(task.id.as_str())
                {
                    continue;
                }
                let id = task.id.clone();
                form = form.child(
                    button(
                        format!("plan-parent-{id}"),
                        &format!("Make part of {}", task.title),
                    )
                    .on_press(move |s: &mut State| {
                        with_draft(s, |d| d.parent_change = Some(Some(id.clone())))
                    }),
                );
            }
        }
        if let Some(deps) = &d.dependencies {
            form = form.child(heading("Dependencies"));
            for id in deps {
                let dep = id.clone();
                let title = lookup_title(p, id).unwrap_or("Existing dependency");
                form = form.child(
                    button(format!("plan-remove-{id}"), &format!("Remove {title}")).on_press(
                        move |s: &mut State| {
                            with_draft(s, |d| {
                                if let Some(deps) = &mut d.dependencies {
                                    deps.retain(|id| id != &dep);
                                }
                            })
                        },
                    ),
                );
            }
            let mut seen = HashSet::new();
            for task in parts.into_iter().chain(&p.rows) {
                if Some(&task.id) == d.id.as_ref()
                    || Some(&task.id) == d.parent.as_ref()
                    || task.state == TaskState::Killed
                    || deps.contains(&task.id)
                    || !seen.insert(task.id.as_str())
                {
                    continue;
                }
                let id = task.id.clone();
                form = form.child(
                    button(
                        format!("plan-dep-{id}"),
                        &format!("Depend on {}", task.title),
                    )
                    .on_press(move |s: &mut State| {
                        with_draft(s, |d| {
                            if let Some(deps) = &mut d.dependencies
                                && !deps.contains(&id)
                            {
                                deps.push(id.clone());
                            }
                        })
                    }),
                );
            }
        }
        form = form.child(button("plan-review", "Review changes").on_press(State::save_plan));
    }
    wrap(form.child(
        button("plan-cancel", "Cancel").on_press(|s: &mut State| s.navigation.work.planning = None),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_edit_preserves_html_and_other_task_fields() {
        let body = Draft {
            id: Some("task".into()),
            version: Some("2026-01-01T00:00:00Z".into()),
            team: "team".into(),
            html: true,
            title: TextEdit::new("Renamed"),
            brief: TextEdit::new("Do not overwrite"),
            initial_deps: vec!["dep-1".into()],
            dependencies: Some(vec!["dep-1".into()]),
            ..Default::default()
        }
        .body()
        .unwrap();
        assert_eq!(string(&body, "title"), Some("Renamed"));
        assert_eq!(string(&body, "version"), Some("2026-01-01T00:00:00Z"));
        for k in [
            "description",
            "descriptionFormat",
            "dependencies",
            "state",
            "ownerAgentId",
        ] {
            assert!(body.get(k).is_none());
        }
    }

    #[test]
    fn creates_parts_moves_and_replaces_dependencies_explicitly() {
        let create = Draft {
            team: "team".into(),
            parent: Some("parent".into()),
            title: TextEdit::new("Part"),
            brief: TextEdit::new("Brief"),
            dependencies: Some(vec!["sib-1".into()]),
            ..Default::default()
        }
        .body()
        .unwrap();
        assert_eq!(string(&create, "parentTaskId"), Some("parent"));
        assert_eq!(string(&create, "description"), Some("Brief"));
        assert_eq!(
            create
                .get("dependencies")
                .and_then(Value::as_array)
                .map(<[_]>::len),
            Some(1)
        );
        assert!(create.get("id").is_none());

        let detach = Draft {
            id: Some("part".into()),
            team: "team".into(),
            title: TextEdit::new("Top"),
            parent_change: Some(None),
            initial_deps: vec!["dep-1".into()],
            dependencies: Some(Vec::new()),
            ..Default::default()
        }
        .body()
        .unwrap();
        assert_eq!(detach.get("parentTaskId"), Some(&Value::Null));
        assert_eq!(
            detach
                .get("dependencies")
                .and_then(Value::as_array)
                .map(<[_]>::len),
            Some(0)
        );
    }
}
