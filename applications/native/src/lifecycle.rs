use super::*;
use crate::design::controls::{button, input};

const STOP_UNKNOWN: &str = "Stop unconfirmed. Check session history.";
const UNKNOWN: &str = "Outcome unknown. Refresh task state before another change.";

#[derive(Clone)]
enum Edit {
    Start(bool),
    Stop,
    Pause,
    Resume,
    Cancel,
    Assign(String),
    Accept,
    Archive,
}
fn patch(id: &str, version: Option<&str>, edit: &Edit) -> Value {
    let (key, value) = match edit {
        Edit::Start(_) => ("startRun", true.into()),
        Edit::Stop => ("paused", "stopped".into()),
        Edit::Pause => ("paused", "hold".into()),
        Edit::Resume => ("paused", Value::Null),
        Edit::Cancel => ("state", "killed".into()),
        Edit::Assign(id) => ("ownerAgentId", id.as_str().into()),
        Edit::Accept => ("state", "accepted".into()),
        Edit::Archive => ("archived", true.into()),
    };
    let mut fields = vec![("id".into(), id.into())];
    if let Some(version) = version {
        fields.push(("version".into(), version.into()));
    }
    if matches!(edit, Edit::Start(true)) {
        fields.push(("state".into(), "accepted".into()));
    }
    fields.push((key.into(), value));
    Value::Object(fields)
}
#[derive(Default)]
pub(super) struct Panel {
    history: Option<Vec<crate::history::Entry>>,
    confirm: bool,
    picker: bool,
    query: TextEdit,
    people: Vec<(String, String)>,
    pending: Option<Pending<Reply>>,
    notice: Option<&'static str>,
    locked: bool,
    stopping: bool,
}
impl Panel {
    pub(super) fn writing(&self) -> bool {
        (self.locked || self.stopping) && self.pending.is_some()
    }
    pub(super) fn message(&self) -> Option<&'static str> {
        self.notice
    }
    pub(super) fn unlock(&mut self) {
        self.locked = false;
        self.confirm = false;
        self.picker = false;
    }
}
enum Reply {
    History(String, Vec<crate::history::Entry>, Option<&'static str>),
    People(String, Vec<(String, String)>),
    Updated(String, Box<TaskDetail>),
    Refresh(String, &'static str),
}
struct Operation {
    id: String,
    version: Option<String>,
    edit: Option<Edit>,
}
impl Request for Operation {
    type Output = Reply;
    fn writes(&self) -> bool {
        self.edit.is_some()
    }
    fn run(self, client: &Client, session: &Session) -> navigation::Result<Reply> {
        if let Some(edit) = self.edit {
            let body = patch(&self.id, self.version.as_deref(), &edit);
            return Ok(match action(client, &session.link, "edit_task", body) {
                Ok(data) => match TaskDetail::parse(&data, &self.id) {
                    Some(mut detail) => {
                        read_owner(client, &session.link, &mut detail);
                        Reply::Updated(self.id, Box::new(detail))
                    }
                    None => Reply::Refresh(self.id, UNKNOWN),
                },
                Err(ApiError::Stale) => Reply::Refresh(
                    self.id,
                    "Task changed on the server. Refreshing task state.",
                ),
                Err(
                    ApiError::Access | ApiError::Denied | ApiError::Repeated | ApiError::Refused,
                ) => Reply::Refresh(self.id, "Change refused. Refreshing task state."),
                Err(ApiError::Unavailable | ApiError::Invalid) => Reply::Refresh(self.id, UNKNOWN),
            });
        }
        let data = action(client, &session.link, "search_users", object([]))
            .map_err(|_| "Agents unavailable.")?;
        let people = data
            .as_array()
            .ok_or("Agents unavailable.")?
            .iter()
            .filter(|p| {
                string(p, "kind") == Some("ai")
                    && string(p, "status") != Some("retired")
                    && string(p, "role") != Some("system")
                    && p.get("run").and_then(Value::as_bool) != Some(true)
            })
            .filter_map(|p| Some((non_empty(string(p, "id")?)?, non_empty(string(p, "name")?)?)))
            .collect();
        Ok(Reply::People(self.id, people))
    }
}
struct Sessions(String, Option<String>);
impl Request for Sessions {
    type Output = Reply;
    fn writes(&self) -> bool {
        self.1.is_some()
    }
    fn run(self, _: &Client, session: &Session) -> navigation::Result<Reply> {
        let notice = self
            .1
            .map(|id| match crate::history::stop(&session.link, &id) {
                Ok(()) => "Stop requested.",
                Err(_) => STOP_UNKNOWN,
            });
        let rows = crate::history::load(&session.link, &self.0)
            .map_err(|_| notice.unwrap_or("Session history unavailable."))?;
        Ok(Reply::History(self.0, rows, notice))
    }
}
fn sessions(s: &mut State, id: &str, stop: Option<String>) {
    if s.navigation.destination != Destination::Work
        || !s.navigation.same_session(&s.status)
        || s.navigation.work.task_id().as_deref() != Some(id)
    {
        return;
    }
    let p = &mut s.navigation.work.lifecycle;
    if p.locked || p.pending.is_some() {
        return;
    }
    if let Some(key) = &stop
        && !p
            .history
            .iter()
            .flatten()
            .any(|r| r.id == *key && r.state != "ended")
    {
        return;
    }
    if let (Ok(session), Some(c)) = (&s.status, &s.commands) {
        p.notice = None;
        p.history = None;
        p.stopping = stop.is_some();
        p.pending = navigation::dispatch(c, session, Sessions(id.into(), stop));
        if p.pending.is_none() {
            p.notice = Some("Session history unavailable.");
        }
    }
}
fn session_rows(
    mut body: El,
    entries: &[crate::history::Entry],
    stop: impl Fn(&mut State, String) + Clone + 'static,
) -> El {
    let label = |words: String| text(words).color(crate::design::theme().ink).wrap();
    if entries.is_empty() {
        body = body.child(label("No sessions found for this task.".into()));
    }
    if entries.len() == crate::history::LIMIT {
        body = body.child(label("Showing up to 40 sessions.".into()));
    }
    for entry in entries {
        let mut parts = vec![
            entry.id.as_str(),
            entry.state.as_str(),
            entry.outcome.as_deref().unwrap_or("No outcome reported"),
        ];
        if let Some(reason) = entry.failure_reason.as_deref() {
            parts.push(reason);
        }
        body = body.child(label(parts.join(" · ")));
        if entry.state != "ended" {
            let id = entry.id.clone();
            let stop = stop.clone();
            body = body.child(
                button(format!("work-session-stop-{id}"), "Stop session")
                    .on_press(move |s: &mut State| stop(s, id.clone())),
            );
        }
    }
    body
}
fn can_start(task: &TaskSummary, active: bool) -> bool {
    !active
        && task.paused.is_none()
        && matches!(
            task.state,
            TaskState::Proposed | TaskState::Hold | TaskState::Accepted | TaskState::InProgress
        )
}
fn start(state: &mut State, target_id: &str, edit: Option<Edit>) {
    if state.navigation.destination != Destination::Work
        || !state.navigation.same_session(&state.status)
    {
        return;
    }
    let p = &mut state.navigation.work;
    let Some(version) = p
        .detail
        .as_ref()
        .filter(|d| p.selected.as_deref() == Some(target_id) && d.task.id == target_id)
        .map(|d| d.updated_at.clone())
    else {
        return;
    };
    if p.lifecycle.pending.is_some() || p.lifecycle.locked {
        return;
    }
    if let Some(Edit::Start(accept)) = &edit
        && !p.detail.as_ref().is_some_and(|d| {
            can_start(&d.task, d.active_run_owner)
                && *accept == matches!(d.task.state, TaskState::Proposed | TaskState::Hold)
        })
    {
        return;
    }
    let writing = edit.is_some();
    p.lifecycle.notice = None;
    if let (Ok(session), Some(commands)) = (&state.status, &state.commands) {
        let op = Operation {
            id: target_id.to_owned(),
            version,
            edit,
        };
        p.lifecycle.pending = navigation::dispatch(commands, session, op);
    }
    p.lifecycle.confirm = false;
    p.lifecycle.locked = writing && p.lifecycle.pending.is_some();
    if p.lifecycle.pending.is_none() {
        p.lifecycle.notice = Some("Change unavailable.");
    }
}
pub(super) fn poll(state: &mut State) -> bool {
    let p = &mut state.navigation.work;
    let fallback = if p.lifecycle.locked {
        UNKNOWN
    } else if p.lifecycle.stopping {
        STOP_UNKNOWN
    } else {
        "Request unavailable. Try again."
    };
    let Some(result) = Pending::poll(&mut p.lifecycle.pending, fallback) else {
        return false;
    };
    p.lifecycle.stopping = false;
    match result {
        Ok(Reply::History(id, entries, notice)) if p.selected.as_deref() == Some(&id) => {
            p.lifecycle.history = Some(entries);
            p.lifecycle.notice = notice;
        }
        Ok(Reply::People(id, people)) if p.selected.as_deref() == Some(id.as_str()) => {
            p.lifecycle.people = people;
            p.lifecycle.picker = true;
        }
        Ok(Reply::Updated(id, mut detail)) if p.selected.as_deref() == Some(id.as_str()) => {
            if detail.owner_name.is_none()
                && let Some(uid) = detail.task.owner_id.as_deref()
            {
                let pick = p.lifecycle.people.iter().find(|x| x.0 == uid).map(|x| &x.1);
                let prev = p
                    .detail
                    .as_ref()
                    .filter(|d| d.task.owner_id.as_deref() == Some(uid));
                detail.owner_name = pick.or_else(|| prev?.owner_name.as_ref()).cloned();
            }
            p.lifecycle.history = None;
            p.detail = Some(*detail);
            p.notice = None;
            p.lifecycle.unlock();
            p.lifecycle.notice = Some("Task updated.");
        }
        Ok(Reply::Refresh(id, message)) if p.selected.as_deref() == Some(id.as_str()) => {
            // A read is safe after any refused or uncertain write; never replay the write.
            p.lifecycle.notice = Some(message);
            p.lifecycle.picker = false;
            p.lifecycle.confirm = false;
            if let (Ok(session), Some(commands)) = (&state.status, &state.commands) {
                let load = Load {
                    id,
                    need_teams: p.teams.is_empty(),
                };
                p.pending = navigation::dispatch(commands, session, load);
            }
        }
        Ok(_) => {}
        Err(message) => p.lifecycle.notice = Some(message),
    }
    true
}
fn control(key: &str, label: &str, task_id: &str, edit: Edit) -> El {
    let task_id = task_id.to_owned();
    button(key, label).on_press(move |s: &mut State| start(s, &task_id, Some(edit.clone())))
}
pub(super) fn view(state: &State, task: &TaskSummary) -> El {
    let p = &state.navigation.work.lifecycle;
    let mut out = col().gap(6.);
    if p.pending.is_some() {
        return out.child(muted("Updating…"));
    }
    if p.locked {
        return out.child(if state.navigation.work.pending.is_some() {
            muted("Refreshing task state…")
        } else {
            button("lifecycle-refresh", "Refresh task state").on_press(State::reload_work)
        });
    }
    let id = task.id.clone();
    out = out.child(
        button(format!("work-history-{id}"), "Session history")
            .on_press(move |s: &mut State| sessions(s, &id, None)),
    );
    if let Some(rows) = &p.history {
        let id = task.id.clone();
        out = session_rows(out, rows, move |s, key| sessions(s, &id, Some(key)));
    }
    if task.state == TaskState::Done {
        return out.child(if task.archived {
            muted("Archived")
        } else {
            control(
                "lifecycle-archive",
                "Archive done task",
                &task.id,
                Edit::Archive,
            )
        });
    }
    if task.state == TaskState::Killed {
        return out;
    }
    let mut controls = row().gap(8.);
    if can_start(
        task,
        state
            .navigation
            .work
            .detail
            .as_ref()
            .is_some_and(|d| d.active_run_owner),
    ) {
        controls = controls.child(control(
            "lifecycle-start",
            "Start run",
            &task.id,
            Edit::Start(matches!(task.state, TaskState::Proposed | TaskState::Hold)),
        ));
    }
    if task.paused != Some(Paused::Stopped) {
        controls = controls.child(control("lifecycle-stop", "Stop task", &task.id, Edit::Stop));
    }
    controls = controls.child(if task.paused == Some(Paused::Stopped) {
        control("lifecycle-resume", "Start again", &task.id, Edit::Resume)
    } else if task.paused.is_some() {
        control("lifecycle-resume", "Resume", &task.id, Edit::Resume)
    } else {
        control("lifecycle-pause", "Pause", &task.id, Edit::Pause)
    });
    if task.paused.is_none() && matches!(task.state, TaskState::Proposed | TaskState::Hold) {
        controls = controls.child(control(
            "lifecycle-accept",
            "Accept",
            &task.id,
            Edit::Accept,
        ));
    }
    out = out.child(el().w_full().scroll_x().child(controls));
    let assign_id = task.id.clone();
    let assign_label = if task.owner_id.is_some() {
        "Reassign"
    } else {
        "Assign"
    };
    out = out.child(
        button("lifecycle-assign", assign_label)
            .on_press(move |s: &mut State| start(s, &assign_id, None)),
    );
    if p.picker {
        out = out.child(
            input(&p.query, "lifecycle-query", "Find agent by name")
                .on_edit(|s: &mut State| &mut s.navigation.work.lifecycle.query),
        );
        let mut shown = 0usize;
        for (id, name) in &p.people {
            if name.to_lowercase().contains(&p.query.text.to_lowercase()) {
                shown += 1;
                out = out.child(control(
                    &format!("lifecycle-agent-{id}"),
                    name,
                    &task.id,
                    Edit::Assign(id.clone()),
                ));
            }
        }
        if p.people.is_empty() {
            out = out.child(muted("No agents available."));
        } else if shown == 0 {
            out = out.child(muted("No matching agents."));
        }
    }
    if p.confirm {
        out = out
            .child(muted("Cancel this task and its parts?"))
            .child(control(
                "lifecycle-confirm",
                "Confirm cancellation",
                &task.id,
                Edit::Cancel,
            ))
            .child(
                button("lifecycle-keep", "Keep task")
                    .on_press(|s: &mut State| s.navigation.work.lifecycle.confirm = false),
            );
    } else {
        out = out.child(
            button("lifecycle-cancel", "Cancel task")
                .on_press(|s: &mut State| s.navigation.work.lifecycle.confirm = true),
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Command;
    use rune::{Env, Key, KeyEvent, Mods, Runtime};
    use std::{io::Write, net::TcpListener, sync::mpsc, thread};

    const EXITS: [&str; 4] = [
        "work-back",
        "work-list",
        "work-review",
        "work-open-conversation",
    ];

    fn no_proxy() -> Client {
        Client::with_config(rune_http::ClientConfig::new().proxy(rune_http::ProxyConfig::None))
    }

    fn task_view(id: &str, state: &str, paused: &str, archived: &str, updated: &str) -> String {
        format!(
            r#"{{"ok":true,"data":{{"task":{{"id":"{id}","teamId":"team-1","ownerAgentId":null,"title":"Task {id}","description":null,"descriptionFormat":"markdown","doneWhen":[],"state":"{state}","dependencies":null,"threadId":"th-1","notes":null,"reasons":[],"paused":{paused},"need":null,"archivedAt":{archived},"updatedAt":"{updated}"}},"ancestors":[],"children":[],"openBelow":{{"input":0,"review":0}},"threadId":"th-1","attachments":[]}}}}"#
        )
    }

    fn summary(id: &str, state: TaskState, paused: Option<Paused>, archived: bool) -> TaskSummary {
        TaskSummary {
            id: id.into(),
            title: "Task".into(),
            team_id: "team".into(),
            state,
            paused,
            need: None,
            owner_id: None,
            archived,
        }
    }

    fn reply_http(stream: &mut std::net::TcpStream, status: &str, body: &str) {
        let len = body.len();
        write!(
            stream,
            "HTTP/1.1 {status}\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n{body}"
        )
        .unwrap();
    }

    fn step(rt: &mut Runtime<State>, jobs: &mpsc::Receiver<Command>, session: &Session) {
        let Command::Screen(_, job) = jobs.try_recv().unwrap() else {
            panic!()
        };
        job(&no_proxy(), session, &|| true);
        rt.update(|s, tx| assert!(s.poll_work(tx)));
    }

    #[test]
    fn session_history_and_stop_are_scoped_to_selected_task() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            for (path, body, response) in [
                (
                    "search_sessions",
                    r#"{"taskId":"part","limit":40}"#,
                    r#"{"ok":true,"data":[{"id":"live","taskId":"part","state":"queued"},{"id":"old","taskId":"part","state":"ended"}]}"#,
                ),
                (
                    "stop_session",
                    r#"{"id":"live"}"#,
                    r#"{"ok":true,"data":null}"#,
                ),
                (
                    "search_sessions",
                    r#"{"taskId":"part","limit":40}"#,
                    r#"{"ok":true,"data":[{"id":"live","taskId":"part","state":"ended","outcome":"stopped"}]}"#,
                ),
            ] {
                let (mut stream, _) = listener.accept().unwrap();
                let req = super::super::tests::read_http(&mut stream);
                assert!(
                    req.starts_with(&format!("POST /api/actions/{path} ")) && req.ends_with(body),
                    "{req}"
                );
                reply_http(&mut stream, "200 OK", response);
            }
        });
        let (mut state, jobs) = super::super::tests::state();
        state.status.as_mut().unwrap().link.endpoint = crate::local::Endpoint::Local(port);
        let session = state.status.clone().unwrap();
        let mut rt = Runtime::new(state, crate::view, (900., 1100.), Env::new(false, 2.));
        rt.update(|s, tx| {
            s.go_new(crate::route::Route::task("part"), tx);
            let _ = jobs.try_recv().unwrap();
            let panel = &mut s.navigation.work;
            panel.pending = None;
            panel.selected = Some("part".into());
            let data = json(&task_view("part", "accepted", "null", "null", "v1")).unwrap();
            let mut detail = TaskDetail::parse(data.get("data").unwrap(), "part").unwrap();
            detail.review_message_id = Some("card".into());
            detail.active_run_owner = true;
            panel.detail = Some(detail);
        });
        rt.frame(1.);
        assert!(rt.find("lifecycle-start").is_none());
        for key in ["work-history-part", "work-session-stop-live"] {
            assert!(rt.find("work-session-stop-old").is_none());
            let (x, y) = rt.find(key).unwrap();
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(1.);
            if key == "work-session-stop-live" {
                for exit in EXITS {
                    let (x, y) = rt.find(exit).unwrap();
                    rt.pointer_down(x, y);
                    rt.pointer_up(x, y);
                    rt.update(|_, tx| tx.focus(exit, false));
                    rt.frame(1.);
                    rt.key(KeyEvent {
                        key: Key::Enter,
                        mods: Mods::default(),
                    });
                    rt.key(KeyEvent {
                        key: Key::Escape,
                        mods: Mods::default(),
                    });
                    rt.frame(1.);
                    rt.update(|s, _| {
                        let work = &s.navigation.work;
                        assert!(
                            work.lifecycle.pending.is_some()
                                && work.selected.as_deref() == Some("part"),
                            "{exit} dropped a queued stop"
                        );
                    });
                }
            }
            step(&mut rt, &jobs, &session);
            rt.frame(1.);
        }
        assert!(rt.find("work-session-stop-live").is_none());
        server.join().unwrap();
    }

    #[test]
    fn wire_writes_once_and_unknown_never_reports_success() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            for (status, body) in [
                ("200 OK", "{}"),
                ("200 OK", r#"{"ok":true,"data":{}}"#),
                (
                    "422 Unprocessable Entity",
                    r#"{"ok":false,"problems":[{"code":"stale"}]}"#,
                ),
                (
                    "200 OK",
                    r#"{"ok":true,"data":[{"id":"a1","kind":"ai","name":"Ada","status":"active","role":"agent","run":false},{"id":"r1","kind":"ai","name":"Run","status":"active","role":"agent","run":true},{"id":"h1","kind":"human","name":"Pat","status":"active","role":"member"},{"id":"s1","kind":"ai","name":"Sys","status":"active","role":"system"},{"id":"x1","kind":"ai","name":"Old","status":"retired","role":"agent"}]}"#,
                ),
            ] {
                let (mut stream, _) = listener.accept().unwrap();
                let req = super::super::tests::read_http(&mut stream);
                assert!(req.to_lowercase().contains("x-api-key: secret"));
                reply_http(&mut stream, status, body);
            }
        });
        let (mut state, _) = super::super::tests::state();
        let session = state.status.as_mut().unwrap();
        session.link.endpoint = crate::local::Endpoint::Local(port);
        let run = |v: Option<&str>, edit| {
            Operation {
                id: "t".into(),
                version: v.map(Into::into),
                edit,
            }
            .run(&no_proxy(), session)
            .unwrap()
        };
        for _ in 0..2 {
            assert!(
                matches!(run(Some("v1"), Some(Edit::Pause)), Reply::Refresh(_, m) if m.starts_with("Outcome unknown"))
            );
        }
        assert!(
            matches!(run(Some("v1"), Some(Edit::Accept)), Reply::Refresh(_, m) if m.contains("changed on the server"))
        );
        assert!(
            matches!(run(None, None), Reply::People(_, p) if p == vec![("a1".into(), "Ada".into())])
        );
        server.join().unwrap();
    }

    #[test]
    fn rune_controls_require_confirmation_and_disable_uncertain_writes() {
        let (state, _) = super::super::tests::state();
        let mut rt = Runtime::new(
            state,
            |s, _| {
                col()
                    .child(view(s, &summary("t", TaskState::Accepted, None, false)))
                    .child(view(
                        s,
                        &summary("p", TaskState::Proposed, Some(Paused::Hold), false),
                    ))
                    .child(view(s, &summary("d", TaskState::Done, None, true)))
            },
            (720., 580.),
            Env::new(false, 2.),
        );
        rt.frame(1. / 60.);
        let has = |rt: &Runtime<State>, key| {
            rt.elements()
                .iter()
                .any(|e| !e.exiting && e.key.as_deref() == Some(key))
        };
        assert!(
            has(&rt, "lifecycle-start") && has(&rt, "lifecycle-stop") && has(&rt, "work-history-t")
        );
        assert!(has(&rt, "lifecycle-cancel") && !has(&rt, "lifecycle-confirm"));
        assert!(!has(&rt, "lifecycle-accept") && !has(&rt, "lifecycle-archive"));
        rt.update(|s, _| s.navigation.work.lifecycle.confirm = true);
        rt.frame(1. / 60.);
        assert!(has(&rt, "lifecycle-confirm"));
        rt.update(|s, _| s.navigation.work.lifecycle.locked = true);
        rt.frame(1. / 60.);
        assert!(!has(&rt, "lifecycle-confirm"));
    }

    #[test]
    fn patches_use_existing_task_contract() {
        assert_eq!(
            patch("t", Some("v1"), &Edit::Start(true)).to_string(),
            r#"{"id":"t","version":"v1","state":"accepted","startRun":true}"#
        );
        assert_eq!(
            patch("t", None, &Edit::Start(false)).to_string(),
            r#"{"id":"t","startRun":true}"#
        );
        assert_eq!(
            string(&patch("t", None, &Edit::Stop), "paused"),
            Some("stopped")
        );
        assert_eq!(
            patch("t", Some("v1"), &Edit::Pause).to_string(),
            r#"{"id":"t","version":"v1","paused":"hold"}"#
        );
        assert_eq!(
            patch("t", None, &Edit::Resume).get("paused"),
            Some(&Value::Null)
        );
        assert_eq!(
            string(&patch("t", None, &Edit::Cancel), "state"),
            Some("killed")
        );
        assert_eq!(
            string(&patch("t", None, &Edit::Assign("a".into())), "ownerAgentId"),
            Some("a")
        );
        assert_eq!(
            string(&patch("t", None, &Edit::Accept), "state"),
            Some("accepted")
        );
        assert_eq!(
            patch("t", None, &Edit::Archive).get("archived"),
            Some(&true.into())
        );
    }

    #[test]
    fn stale_target_close_reset_real_refresh_and_unlock() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let cases = [
                (
                    "edit_task",
                    r#""version":"v1""#,
                    "200 OK",
                    task_view("t1", "accepted", r#""hold""#, "null", "v2"),
                ),
                (
                    "edit_task",
                    r#""version":"v2""#,
                    "500 Internal Server Error",
                    "err".into(),
                ),
                (
                    "open_task",
                    r#""id":"t1""#,
                    "500 Internal Server Error",
                    "err".into(),
                ),
                (
                    "open_task",
                    r#""id":"t1""#,
                    "200 OK",
                    task_view("t1", "accepted", "null", "null", "v3"),
                ),
            ];
            for (path, must_have, status, body) in cases {
                let (mut stream, _) = listener.accept().unwrap();
                let req = super::super::tests::read_http(&mut stream);
                assert!(
                    req.starts_with(&format!("POST /api/actions/{path} "))
                        && req.contains(must_have),
                    "{req}"
                );
                reply_http(&mut stream, status, &body);
            }
        });
        let (mut state, jobs) = super::super::tests::state();
        state.status.as_mut().unwrap().link.endpoint = crate::local::Endpoint::Local(port);
        let session = state.status.clone().unwrap();
        let mut rt = Runtime::new(state, crate::view, (720., 580.), Env::new(false, 2.));
        rt.update(|s, tx| s.go_new(crate::route::Route::task("t1"), tx));
        let _ = jobs.try_recv().unwrap();

        let v1 = task_view("t1", "accepted", "null", "null", "v1");
        let detail = TaskDetail::parse(json(&v1).unwrap().get("data").unwrap(), "t1").unwrap();
        rt.update(|s, _| {
            s.navigation.work.selected = Some("t1".into());
            start(s, "t1", Some(Edit::Pause));
            s.navigation.work.detail = Some(detail.clone());
            start(s, "other-task", Some(Edit::Pause));
        });
        assert!(jobs.try_recv().is_err());

        rt.update(|s, tx| {
            s.navigation.work.lifecycle.confirm = true;
            s.navigation.work.lifecycle.locked = true;
            s.close_work_detail(tx);
        });
        let lc = &rt.state.navigation.work.lifecycle;
        assert!(!lc.confirm && !lc.locked);

        rt.update(|s, tx| {
            s.go_new(crate::route::Route::task("t1"), tx);
            while jobs.try_recv().is_ok() {}
            s.navigation.work.pending = None;
            s.navigation.work.selected = Some("t1".into());
            s.navigation.work.detail = Some(detail);
            start(s, "t1", Some(Edit::Pause));
        });
        step(&mut rt, &jobs, &session);
        let w = &rt.state.navigation.work;
        assert!(
            !w.lifecycle.locked && w.detail.as_ref().unwrap().task.paused == Some(Paused::Hold)
        );

        rt.update(|s, _| start(s, "t1", Some(Edit::Resume)));
        step(&mut rt, &jobs, &session);
        assert!(rt.state.navigation.work.lifecycle.locked);
        step(&mut rt, &jobs, &session);
        assert!(rt.state.navigation.work.lifecycle.locked);
        rt.update(|s, _| s.reload_work());
        step(&mut rt, &jobs, &session);
        let w = &rt.state.navigation.work;
        assert!(!w.lifecycle.locked && w.detail.as_ref().unwrap().task.paused.is_none());
        server.join().unwrap();
    }
}
