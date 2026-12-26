use super::*;
use crate::design::controls::{Css, button, chip, input};

const UNCERTAIN: &str = "Save not confirmed. Try again. It won’t be saved twice.";
const STALE: &str = "This task changed since you opened it. Reload work before trying again.";
const REJECTED: &str = "Workspace declined these changes. Check the parent or dependencies.";

#[derive(Default)]
pub(super) struct Draft {
    key: crate::transport::WriteKey,
    id: Option<String>,
    version: Option<String>,
    parent: Option<String>,
    current_parent: Option<String>,
    parent_change: Option<Option<String>>,
    team: String,
    html: bool,
    pub(super) title: TextEdit,
    initial_brief: String,
    pub(super) brief: TextEdit,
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
            if let Some(v) = self.version.as_deref().and_then(non_empty) {
                fields.push(("version", v.into()));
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
        if edit && self.brief.text != self.initial_brief
            || !edit && !self.brief.text.trim().is_empty()
        {
            let description = if self.html {
                self.version.as_deref().and_then(non_empty)?;
                (!self.brief.text.trim().is_empty()).then(|| self.brief.text.clone())
            } else {
                non_empty(&self.brief.text)
            };
            fields.push(("description", description.map_or(Value::Null, Value::from)));
            fields.push((
                "descriptionFormat",
                if self.html { "html" } else { "markdown" }.into(),
            ));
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

struct Save(Value, crate::transport::WriteKey);

impl Request for Save {
    type Output = SaveOutcome;
    fn writes(&self) -> bool {
        true
    }

    fn run(self, client: &Client, session: &Session) -> navigation::Result<SaveOutcome> {
        let expected = string(&self.0, "id").map(str::to_owned);
        let data = match self
            .1
            .write(|| action(client, &session.link, "edit_task", self.0))
        {
            Ok(data) => data,
            Err(ApiError::Access) => return Ok((true, ACCESS_DENIED)),
            Err(ApiError::Denied) => return Ok((true, ITEM_UNAVAILABLE)),
            Err(ApiError::Stale) => return Ok((true, STALE)),
            Err(ApiError::Repeated | ApiError::Refused) => return Ok((false, REJECTED)),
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
        p.close_brief_preview();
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
            d.notice = Some(
                if d.html
                    && d.id.is_some()
                    && d.brief.text != d.initial_brief
                    && non_empty(&d.title.text).is_some()
                    && d.version.as_deref().and_then(non_empty).is_none()
                {
                    "Reload the task before changing its HTML."
                } else {
                    "Choose a team and enter a title."
                },
            );
            return;
        };
        if !d.confirmed {
            d.notice = None;
            d.confirmed = true;
            return;
        }
        d.sent = true;
        if let (Ok(session), Some(commands)) = (&self.status, &self.commands) {
            d.pending = navigation::dispatch(commands, session, Save(body, d.key.clone()));
        }
        d.notice = Some(if d.pending.is_some() {
            "Saving…"
        } else {
            UNCERTAIN
        });
    }
}

fn retry(s: &mut State) {
    if let Some(d) = &mut s.navigation.work.planning
        && d.pending.is_none()
        && d.notice == Some(UNCERTAIN)
    {
        d.sent = false;
        s.save_plan();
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
        form = form.child(line("Title", &d.title.text));
        if d.pending.is_none() && d.notice == Some(UNCERTAIN) {
            form = form.child(button("plan-retry", "Try again").on_press(retry));
        }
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
            muted(if d.brief.text == d.initial_brief {
                "HTML brief unchanged."
            } else if d.brief.text.trim().is_empty() {
                "Remove HTML brief."
            } else {
                "Replace HTML brief with edited source."
            })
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
                    chip(format!("plan-team-{id}"), &team.name, d.team == id)
                        .on_press(move |s: &mut State| with_draft(s, |d| d.team = id.clone())),
                );
            }
        }
        form = form.child(
            input(&d.title, "plan-title", "Title")
                .on_edit(|s: &mut State| &mut s.navigation.work.planning.as_mut().unwrap().title),
        );
        form = form.child(if d.html {
            col().gap(5.).w_full().child(heading("HTML source")).child(
                rune::auto_grow(
                    rune::text_input(&d.brief, TextStyle::new(15., 400.))
                        .highlight()
                        .label("HTML source")
                        .key("plan-brief")
                        .indent_with_tab(false)
                        .return_inserts_newline(true)
                        .w_full()
                        .color(Color::srgb(INK))
                        .on_edit_opt(|s: &mut State| {
                            s.navigation
                                .work
                                .planning
                                .as_mut()
                                .filter(|draft| {
                                    draft.html && !draft.confirmed && !draft.is_locked()
                                })
                                .map(|d| &mut d.brief)
                        }),
                    3,
                    12,
                )
                .key("brief-scroll")
                .fill(Color::srgb(0xffffff))
                .padding(8.),
            )
        } else {
            input(&d.brief, "plan-brief", "Brief")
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
    fn a_new_task_survives_a_lost_reply_and_a_dropped_connection() {
        use crate::{app::Command, transport};
        const SAVED: &str = r#"{"ok":true,"data":{"task":{"id":"t","teamId":"team","ownerAgentId":null,"title":"Ship","description":null,"doneWhen":[],"state":"proposed","dependencies":null,"threadId":"th","notes":null,"reasons":[],"paused":null,"need":null,"updatedAt":"2026"},"ancestors":[],"children":[],"openBelow":{"input":0,"review":0},"threadId":"th"}}"#;
        let (mut s, jobs) = super::super::tests::state();
        let (tell, updates) = std::sync::mpsc::channel();
        s.updates = Some(updates);
        s.go_new(crate::route::Page::Work.into(), &mut Tx::default());
        s.navigation.work.pending = None;
        s.navigation.work.planning = Some(Draft {
            team: "team".into(),
            title: TextEdit::new("Ship"),
            ..Default::default()
        });
        while jobs.try_recv().is_ok() {}
        s.save_plan();
        s.save_plan();
        let (port, server) = transport::serve(vec![None, None, None, Some((200, SAVED))]);
        let online = s.status.clone();
        let mut session = online.clone().unwrap();
        session.link.endpoint = crate::local::Endpoint::Local(port);
        let run = || {
            let Command::Screen(_, job) = jobs.try_recv().unwrap() else {
                panic!("expected a save");
            };
            job(&transport::client(), &session, &|| true)
        };
        assert!(!run());
        assert!(transport::take_unsaved());

        // The connection drops before the screen hears back, then returns.
        for status in [Err(crate::api::OFFLINE), online.clone()] {
            tell.send((status, None, false)).unwrap();
            crate::poll(&mut s, 0., &mut Tx::default());
        }
        let draft = s.navigation.work.planning.as_ref().unwrap();
        assert_eq!(draft.title.text, "Ship");
        assert_eq!(draft.notice, Some(UNCERTAIN));
        assert!(draft.is_locked(), "the words of a retry cannot change");

        retry(&mut s);
        assert!(!run());
        assert!(poll(&mut s));
        let draft = s.navigation.work.planning.as_ref().unwrap();
        assert_eq!(draft.notice, Some("Saved. Reload work to see changes."));
        let seen = server.join().unwrap();
        let key = |r: &String| transport::header(r, "X-HyperIdle-Write").map(str::to_owned);
        let body = |r: &String| r.split_once("\r\n\r\n").unwrap().1.to_owned();
        for r in &seen {
            assert_eq!((key(r), body(r)), (key(&seen[0]), body(&seen[0])));
        }

        // Another person never sees it.
        tell.send((Err(crate::app::IDENTITY_CHANGED), None, false))
            .unwrap();
        crate::poll(&mut s, 0., &mut Tx::default());
        assert!(s.navigation.work.planning.is_none());
    }

    #[test]
    fn a_save_outlives_its_screen_and_says_when_it_failed() {
        use crate::{app, transport};
        let (mut s, jobs) = super::super::tests::state();
        let (tell, updates) = std::sync::mpsc::channel();
        s.updates = Some(updates);
        s.go_new(crate::route::Page::Work.into(), &mut Tx::default());
        let app::Command::Screen(session, search) = jobs.try_recv().unwrap() else {
            panic!("expected a search");
        };
        s.navigation.work.planning = Some(Draft {
            team: "team".into(),
            title: TextEdit::new("Ship"),
            ..Default::default()
        });
        s.save_plan();
        s.save_plan();
        let app::Command::Screen(_, save) = jobs.try_recv().unwrap() else {
            panic!("expected a save");
        };
        s.close_screen(&mut Tx::default());
        let client = transport::client();
        assert!(!search(&client, &session, &|| panic!("a read is dropped")));
        let (port, server) = transport::serve(vec![Some((422, "{}"))]);
        let mut session = session;
        session.link.endpoint = crate::local::Endpoint::Local(port);
        assert!(save(&client, &session, &|| true), "nobody is waiting");
        assert!(transport::take_unsaved());
        assert!(server.join().unwrap()[0].contains("Ship"));

        tell.send((s.status.clone(), Some(app::LOST), false))
            .unwrap();
        crate::poll(&mut s, 0., &mut Tx::default());
        let mut rt = rune::Runtime::new(s, crate::view, (900., 600.), rune::Env::new(false, 2.));
        rt.frame(1.);
        let (x, y) = rt.find("lost-dismiss").expect("shown on any screen");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.);
        assert!(!rt.state.lost);
    }

    #[test]
    fn title_edit_preserves_html_and_other_task_fields() {
        let body = Draft {
            id: Some("task".into()),
            version: Some("2026-01-01T00:00:00Z".into()),
            team: "team".into(),
            html: true,
            title: TextEdit::new("Renamed"),
            initial_brief: "Do not overwrite".into(),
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
    fn edit_html_keeps_format_and_checks_revision() {
        let mut draft = Draft {
            id: Some("task".into()),
            title: TextEdit::new("Page"),
            initial_brief: "<b>Old</b>".into(),
            html: true,
            brief: TextEdit::new("  <b>New</b>  "),
            ..Default::default()
        };
        assert!(draft.body().is_none());
        draft.version = Some("revision".into());
        let body = draft.body().unwrap();
        assert_eq!(string(&body, "description"), Some("  <b>New</b>  "));
        assert_eq!(string(&body, "descriptionFormat"), Some("html"));
        assert_eq!(string(&body, "version"), Some("revision"));
        draft.brief = TextEdit::new("  ");
        assert_eq!(draft.body().unwrap().get("description"), Some(&Value::Null));
    }

    #[test]
    fn html_missing_version_notice_blank_version_and_markdown_unaffected() {
        let (mut s, _jobs) = super::super::tests::state();
        s.go_new(crate::route::Page::Work.into(), &mut Tx::default());
        s.navigation.work.planning = Some(Draft {
            id: Some("task".into()),
            version: None,
            team: "team".into(),
            html: true,
            title: TextEdit::new("   "),
            initial_brief: "<b>Keep</b>".into(),
            brief: TextEdit::new("<b>Keep</b>"),
            ..Default::default()
        });
        s.save_plan();
        assert_eq!(
            s.navigation.work.planning.as_ref().unwrap().notice,
            Some("Choose a team and enter a title.")
        );

        let blank_ver = Draft {
            id: Some("task".into()),
            version: Some("   ".into()),
            team: "team".into(),
            html: true,
            title: TextEdit::new("Renamed"),
            initial_brief: "<b>Keep</b>".into(),
            brief: TextEdit::new("<b>Keep</b>"),
            ..Default::default()
        }
        .body()
        .unwrap();
        assert!(blank_ver.get("version").is_none());

        s.navigation.work.planning = Some(Draft {
            id: Some("task".into()),
            version: Some("   ".into()),
            team: "team".into(),
            html: true,
            title: TextEdit::new("Page"),
            initial_brief: "<b>Old</b>".into(),
            brief: TextEdit::new("<b>New</b>"),
            ..Default::default()
        });
        s.save_plan();
        assert_eq!(
            s.navigation.work.planning.as_ref().unwrap().notice,
            Some("Reload the task before changing its HTML.")
        );

        // Markdown edits remain unaffected: trimmed, markdown format, no version required.
        let mut md = Draft {
            id: Some("md".into()),
            team: "team".into(),
            html: false,
            title: TextEdit::new("Doc"),
            initial_brief: "Old".into(),
            brief: TextEdit::new("Old"),
            ..Default::default()
        };
        let title_only = md.body().unwrap();
        assert!(title_only.get("description").is_none());
        assert!(title_only.get("descriptionFormat").is_none());
        md.brief = TextEdit::new("  Updated  ");
        let edited = md.body().unwrap();
        assert_eq!(string(&edited, "description"), Some("Updated"));
        assert_eq!(string(&edited, "descriptionFormat"), Some("markdown"));
        md.brief = TextEdit::new("   ");
        let cleared = md.body().unwrap();
        assert_eq!(cleared.get("description"), Some(&Value::Null));
        assert_eq!(string(&cleared, "descriptionFormat"), Some("markdown"));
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
