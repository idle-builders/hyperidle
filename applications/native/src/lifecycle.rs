use super::*;
use crate::design::controls::{button, input};
use crate::{navigation::Request, sidebar_lists::Paused};
use rune::{TextEdit, row, text};

const STOP_UNKNOWN: &str = "Stop unconfirmed. Check session history.";
const UNKNOWN: &str = "Outcome unknown. Refresh task state before another change.";

fn muted(copy: &str) -> El {
    text(copy.to_owned())
        .color(crate::design::theme().ink_3)
        .wrap()
}
fn non_empty(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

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
    /// The task was read again: what was written is in it, unless the write is still out.
    pub(super) fn read_again(&mut self) {
        if self.pending.is_none() {
            self.locked = false;
            self.confirm = false;
            self.picker = false;
        }
    }
}
enum Reply {
    History(String, Vec<crate::history::Entry>, Option<&'static str>),
    People(String, Vec<(String, String)>),
    Updated(String),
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
                Ok(data) if data.get("task").and_then(|t| string(t, "id")) == Some(&self.id) => {
                    Reply::Updated(self.id)
                }
                Ok(_) => Reply::Refresh(self.id, UNKNOWN),
                Err(ApiError::Stale) => Reply::Refresh(
                    self.id,
                    "Task changed on the server. Refreshing task state.",
                ),
                Err(ApiError::Access | ApiError::Refused) => {
                    Reply::Refresh(self.id, "Change refused. Refreshing task state.")
                }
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
fn can_start(task: &Value, active: bool) -> bool {
    !active
        && paused(task).is_none()
        && matches!(
            task_state(task),
            Some(
                TaskState::Proposed | TaskState::Hold | TaskState::Accepted | TaskState::InProgress
            )
        )
}
/// Accepting on start is what a task nobody has accepted needs.
fn accepts(task: &Value) -> bool {
    matches!(
        task_state(task),
        Some(TaskState::Proposed | TaskState::Hold)
    )
}
fn start(state: &mut State, target_id: &str, edit: Option<Edit>) {
    if state.navigation.destination != Destination::Work
        || !state.navigation.same_session(&state.status)
    {
        return;
    }
    let p = &mut state.navigation.work;
    let Some(task) = p
        .selected_task()
        .filter(|t| string(t, "id") == Some(target_id))
    else {
        return;
    };
    let version = string(task, "updatedAt").map(str::to_owned);
    if let Some(Edit::Start(accept)) = &edit
        && !(can_start(task, p.active_run_owner()) && *accept == accepts(task))
    {
        return;
    }
    if p.lifecycle.pending.is_some() || p.lifecycle.locked {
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
        Ok(Reply::History(id, entries, notice)) if p.task_id().as_deref() == Some(&id) => {
            p.lifecycle.history = Some(entries);
            p.lifecycle.notice = notice;
        }
        Ok(Reply::People(id, people)) if p.task_id().as_deref() == Some(id.as_str()) => {
            p.lifecycle.people = people;
            p.lifecycle.picker = true;
        }
        Ok(Reply::Updated(id)) if p.task_id().as_deref() == Some(id.as_str()) => {
            p.lifecycle.history = None;
            p.lifecycle.notice = Some("Task updated.");
            state.reload_work();
        }
        Ok(Reply::Refresh(id, message)) if p.task_id().as_deref() == Some(id.as_str()) => {
            // A read is safe after any refused or uncertain write; never replay the write.
            p.lifecycle.notice = Some(message);
            p.lifecycle.picker = false;
            p.lifecycle.confirm = false;
            state.reload_work();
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
pub(super) fn view(state: &State, task: &Value) -> El {
    let task_id = string(task, "id").unwrap_or_default();
    let p = &state.navigation.work.lifecycle;
    let mut out = col().gap(6.);
    if p.pending.is_some() {
        return out.child(muted("Updating…"));
    }
    if p.locked {
        return out
            .child(button("lifecycle-refresh", "Refresh task state").on_press(State::reload_work));
    }
    let id = task_id.to_owned();
    out = out.child(
        button(format!("work-history-{id}"), "Session history")
            .on_press(move |s: &mut State| sessions(s, &id, None)),
    );
    if let Some(rows) = &p.history {
        let id = task_id.to_owned();
        out = session_rows(out, rows, move |s, key| sessions(s, &id, Some(key)));
    }
    let state_of = task_state(task);
    if state_of == Some(TaskState::Done) {
        return out.child(if string(task, "archivedAt").is_some() {
            muted("Archived")
        } else {
            control(
                "lifecycle-archive",
                "Archive done task",
                task_id,
                Edit::Archive,
            )
        });
    }
    if state_of == Some(TaskState::Killed) {
        return out;
    }
    let mut controls = row().gap(8.).flex_wrap();
    let paused = paused(task);
    if can_start(task, state.navigation.work.active_run_owner()) {
        controls = controls.child(control(
            "lifecycle-start",
            "Start run",
            task_id,
            Edit::Start(accepts(task)),
        ));
    }
    if paused != Some(Paused::Stopped) {
        controls = controls.child(control("lifecycle-stop", "Stop task", task_id, Edit::Stop));
    }
    controls = controls.child(if paused == Some(Paused::Stopped) {
        control("lifecycle-resume", "Start again", task_id, Edit::Resume)
    } else if paused.is_some() {
        control("lifecycle-resume", "Resume", task_id, Edit::Resume)
    } else {
        control("lifecycle-pause", "Pause", task_id, Edit::Pause)
    });
    if paused.is_none() && accepts(task) {
        controls = controls.child(control("lifecycle-accept", "Accept", task_id, Edit::Accept));
    }
    out = out.child(controls);
    let assign_id = task_id.to_owned();
    let assign_label = if string(task, "ownerAgentId").is_some() {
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
                    task_id,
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
                task_id,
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
    use crate::{navigation::refresh_tests::Live, work::tests::until};
    use rune::{Env, Runtime};
    use std::{io::Write, net::TcpListener, thread};

    fn no_proxy() -> Client {
        Client::with_config(rune_http::ClientConfig::new().proxy(rune_http::ProxyConfig::None))
    }

    fn task(id: &str, state: &str, paused: &str, updated: &str) -> String {
        format!(
            r#"{{"task":{{"id":"{id}","title":"Task {id}","state":"{state}","paused":{paused},"threadId":"th-1","updatedAt":"{updated}"}},"ancestors":[],"children":[]}}"#
        )
    }

    fn reply_http(stream: &mut std::net::TcpStream, status: &str, body: &str) {
        let len = body.len();
        write!(
            stream,
            "HTTP/1.1 {status}\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n{body}"
        )
        .unwrap();
    }

    fn has(rt: &Runtime<State>, key: &str) -> bool {
        rt.elements()
            .iter()
            .any(|e| !e.exiting && e.key.as_deref() == Some(key))
    }

    /// The task page of `t`, once it and the follow lookup have answered.
    fn open(live: &mut Live, data: &str) {
        live.answer("open_task", data);
        live.answer("open_user", r#"{"user":{"id":"u"},"follows":[]}"#);
        live.rt.update(|s, tx| {
            s.go(crate::route::Route::task("t"), tx);
        });
        until(live, |live| has(&live.rt, "work-history-t"));
    }

    #[test]
    fn a_queued_stop_keeps_the_page_and_is_scoped_to_the_picked_task() {
        let mut live = Live::new();
        live.answer(
            "search_sessions",
            r#"[{"id":"live","taskId":"t","state":"queued"},{"id":"old","taskId":"t","state":"ended"}]"#,
        );
        live.answer("stop_session", "null");
        open(&mut live, &task("t", "accepted", "null", "v1"));
        live.click("work-history-t");
        until(&mut live, |live| has(&live.rt, "work-session-stop-live"));
        assert!(!has(&live.rt, "work-session-stop-old"));

        live.click("work-session-stop-live");
        live.click("task-conversation");
        live.rt.update(|s, tx| {
            s.go(crate::route::Route::task("other"), tx);
        });
        let panel = &live.rt.state.navigation.work;
        assert!(panel.held() && panel.task_id().as_deref() == Some("t"));
        until(&mut live, |live| !live.rt.state.navigation.work.held());
        let stops = live.sent();
        let stops = stops.iter().filter(|r| r.starts_with("stop_session "));
        assert_eq!(stops.collect::<Vec<_>>(), [r#"stop_session {"id":"live"}"#]);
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
                let of = |raw: &str| view(s, &json(raw).unwrap());
                col()
                    .child(of(r#"{"id":"t","state":"accepted"}"#))
                    .child(of(r#"{"id":"p","state":"proposed","paused":"hold"}"#))
                    .child(of(r#"{"id":"d","state":"done","archivedAt":"v1"}"#))
            },
            (720., 580.),
            Env::new(false, 2.),
        );
        rt.frame(1. / 60.);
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
    fn a_write_is_locked_until_the_task_is_read_again() {
        let mut live = Live::new();
        open(&mut live, &task("t", "accepted", "null", "v1"));
        live.rt
            .update(|s, _| start(s, "other-task", Some(Edit::Pause)));
        assert!(!live.rt.state.navigation.work.held());

        live.answer("edit_task", &task("t", "accepted", r#""hold""#, "v2"));
        live.answer("open_task", &task("t", "accepted", r#""hold""#, "v2"));
        live.click("lifecycle-pause");
        assert!(live.rt.state.navigation.work.held());
        until(&mut live, |live| has(&live.rt, "lifecycle-resume"));
        assert!(live.shows("On hold") && live.shows("Task updated."));

        // An answer that cannot be read stays locked until the task reads.
        live.fail("edit_task");
        live.fail("open_task");
        live.click("lifecycle-resume");
        until(&mut live, |live| has(&live.rt, "failed"));
        live.answer("open_task", &task("t", "accepted", "null", "v3"));
        live.click("failed-retry");
        until(&mut live, |live| has(&live.rt, "lifecycle-pause"));
        let writes = live.sent();
        let writes: Vec<_> = writes
            .iter()
            .filter(|r| r.starts_with("edit_task "))
            .collect();
        assert_eq!(
            writes,
            [
                r#"edit_task {"id":"t","version":"v1","paused":"hold"}"#,
                r#"edit_task {"id":"t","version":"v2","paused":null}"#,
            ]
        );
    }
}
