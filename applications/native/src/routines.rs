#[path = "authoring.rs"]
mod authoring;
use crate::design::controls::{Css, button};
use crate::route::Route;
use crate::{
    State,
    app::Session,
    navigation::{self, Destination, Pending, Request},
    reader::{object, post, string},
};
use rune::{Color, El, Key, Mods, ScrollSpec, TextStyle, Tx, col, row, text};
use rune_http::Client;
use rune_json::Value;
use std::collections::HashSet;

const INK: u32 = 0x282622;
const MUTED: u32 = 0x655e53;
const ERROR: &str = "Workflows unavailable. Refresh to check current state.";

#[derive(Debug, PartialEq)]
struct Workflow {
    raw: Value,
    id: String,
    name: String,
    paused: bool,
    details: String,
}

fn non_empty<'a>(value: &'a Value, field: &str) -> Option<&'a str> {
    string(value, field)
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn parse_who(step: &Value) -> navigation::Result<String> {
    let who = step.get("who").ok_or(ERROR)?;
    match string(who, "type") {
        Some("program") => Ok(format!(
            "Program: {}",
            non_empty(who, "program").ok_or(ERROR)?
        )),
        Some("agent") => Ok(format!(
            "Agent: {}",
            non_empty(who, "agentId").ok_or(ERROR)?
        )),
        Some("person") => Ok(format!(
            "Person: {}",
            non_empty(who, "userId").ok_or(ERROR)?
        )),
        _ => Err(ERROR),
    }
}

fn format_step(step: &Value) -> navigation::Result<String> {
    let who = parse_who(step)?;
    let mut parts = Vec::new();
    if let Some(event) = non_empty(step, "event") {
        parts.push(format!("Trigger: {event}"));
        if let Some(filter) = step.get("filter").filter(|value| !value.is_null()) {
            let mut filters = Vec::new();
            for (field, label) in [("state", "state"), ("step", "step"), ("objectId", "object")] {
                if let Some(value) = non_empty(filter, field) {
                    filters.push(format!("{label}={value}"));
                }
            }
            if !filters.is_empty() {
                parts.push(format!("Filter: {}", filters.join(", ")));
            }
        }
    } else if let Some(schedule) = non_empty(step, "schedule") {
        parts.push(format!("Schedule: {schedule}"));
        if let Some(next) = non_empty(step, "nextRunAt") {
            parts.push(format!("Next run: {next}"));
        }
    } else {
        parts.push("Trigger: Manual".into());
    }
    parts.push(who);
    if let Some(prompt) = non_empty(step, "prompt") {
        parts.push(format!("Prompt: {prompt}"));
    }
    Ok(parts.join(" · "))
}

fn parse(value: &Value) -> navigation::Result<Vec<Workflow>> {
    let rows = value.as_array().ok_or(ERROR)?;
    let mut seen = HashSet::new();
    let mut workflows = Vec::with_capacity(rows.len());
    for row in rows {
        let id = non_empty(row, "id").ok_or(ERROR)?;
        if !seen.insert(id) {
            return Err(ERROR);
        }
        let name = non_empty(row, "name").ok_or(ERROR)?;
        let paused = row.get("paused").and_then(Value::as_bool).ok_or(ERROR)?;
        let steps = row.get("steps").and_then(Value::as_array).ok_or(ERROR)?;
        let details = if steps.is_empty() {
            "No steps".into()
        } else {
            steps
                .iter()
                .map(format_step)
                .collect::<navigation::Result<Vec<_>>>()?
                .join("\n")
        };
        workflows.push(Workflow {
            raw: row.clone(),
            id: id.into(),
            name: name.into(),
            paused,
            details,
        });
    }
    Ok(workflows)
}

enum Action {
    Load,
    Run(String),
    Remove(String),
    Set(String, bool),
}

pub(crate) fn set_paused(
    client: &Client,
    session: &Session,
    id: &str,
    paused: bool,
) -> navigation::Result<()> {
    let edited = post(
        client,
        &session.link,
        "/api/actions/edit_workflow",
        object([(
            "change",
            Value::Array(vec![object([
                ("id", id.into()),
                ("paused", Value::Bool(paused)),
            ])]),
        )]),
    )
    .map_err(|_| ERROR)?;
    if !parse(&edited)?
        .iter()
        .any(|workflow| workflow.id == id && workflow.paused == paused)
    {
        return Err(ERROR);
    }
    Ok(())
}
impl Request for Action {
    type Output = Vec<Workflow>;
    fn writes(&self) -> bool {
        !matches!(self, Self::Load)
    }

    fn run(self, client: &Client, session: &Session) -> navigation::Result<Self::Output> {
        let removed = if let Self::Remove(id) = &self {
            Some(id.clone())
        } else {
            None
        };
        if let Self::Run(id) | Self::Remove(id) = &self {
            let kind = if removed.is_some() { "remove" } else { "run" };
            let result = post(
                client,
                &session.link,
                "/api/actions/edit_workflow",
                object([(kind, Value::Array(vec![id.as_str().into()]))]),
            )
            .map_err(|_| ERROR)?;
            let ack = parse(&result)?;
            let confirmed = if removed.is_some() {
                ack.is_empty()
            } else {
                ack.len() == 1
                    && raw_steps(&ack[0].raw)
                        .iter()
                        .any(|step| string(step, "id") == Some(id.as_str()))
            };
            if !confirmed {
                return Err(ERROR);
            }
        }
        if let Self::Set(id, paused) = self {
            set_paused(client, session, &id, paused)?;
        }
        let value = post(
            client,
            &session.link,
            "/api/actions/search_workflows",
            object([]),
        )
        .map_err(|_| ERROR)?;
        let rows = parse(&value)?;
        if removed.is_some_and(|id| rows.iter().any(|row| row.id == id)) {
            return Err(ERROR);
        }
        Ok(rows)
    }
}

#[derive(Default)]
pub struct Panel {
    source: Option<(String, Option<String>)>,
    editor: authoring::Editor,
    rows: Vec<Workflow>,
    pending: Option<Pending<Vec<Workflow>>>,
    again: navigation::Again<Vec<Workflow>>,
    updating: bool,
    removing: Option<String>,
    notice: Option<&'static str>,
    focus_after: Option<String>,
}

impl Panel {
    pub(crate) fn reread(&mut self) {
        self.again.ask();
    }
}

impl State {
    pub(crate) fn open_workflow_source(&mut self, source: (String, Option<String>), tx: &mut Tx) {
        if self.open_destination(Destination::Workflows, "workflows-refresh", tx) {
            let key = format!("workflow-source-{}", source.0);
            self.navigation.routines.source = Some(source);
            self.request_routines(Action::Load, Some(key), tx);
        }
    }

    pub fn load_routines(&mut self, tx: &mut Tx) {
        self.navigation.routines.editor = Default::default();
        self.request_routines(Action::Load, None, tx);
    }

    fn request_routines(&mut self, action: Action, focus_after: Option<String>, tx: &mut Tx) {
        if self.navigation.destination != Destination::Workflows {
            return;
        }
        if !self.navigation.same_session(&self.status) {
            self.suspend_screens();
            tx.clear_text_selection();
            return;
        }
        let panel = &self.navigation.routines;
        if panel.pending.is_some()
            || panel.editor.pending()
            || (!matches!(action, Action::Load) && panel.editor.uncertain)
        {
            return;
        }
        let updating = !matches!(action, Action::Load);
        let panel = &mut self.navigation.routines;
        panel.removing = None;
        panel.notice = None;
        panel.updating = updating;
        panel.focus_after = focus_after;
        panel.again = Default::default();
        panel.pending = match (&self.status, &self.commands) {
            (Ok(session), Some(commands)) => navigation::dispatch(commands, session, action),
            _ => None,
        };
        if panel.pending.is_none() {
            panel.rows.clear();
            panel.updating = false;
            panel.notice = Some(ERROR);
            if panel.focus_after.take().is_some() {
                tx.focus("workflows-refresh", false);
            }
        }
    }

    pub fn poll_routines(&mut self, tx: &mut Tx) -> bool {
        if self.navigation.destination != Destination::Workflows {
            return false;
        }
        if !self.navigation.same_session(&self.status) {
            self.suspend_screens();
            tx.clear_text_selection();
            return true;
        }
        let panel = &mut self.navigation.routines;
        if panel.pending.is_some() || panel.editor.pending() {
            panel.again.put_off();
        }
        let author_changed = self.poll_author(tx);
        let panel = &mut self.navigation.routines;
        let Some(result) = Pending::poll(&mut panel.pending, ERROR) else {
            // What changed elsewhere, under the form and the focus as they are.
            let (Ok(session), Some(commands)) = (&self.status, &self.commands) else {
                return author_changed;
            };
            if panel.pending.is_some() || panel.editor.pending() {
                return author_changed;
            }
            return match panel.again.poll(commands, session, || Action::Load) {
                Some(Ok(rows)) if rows != panel.rows => {
                    panel.rows = rows;
                    true
                }
                _ => author_changed,
            };
        };
        let was_updating = panel.updating;
        panel.updating = false;
        panel.removing = None;
        let restore = panel.focus_after.take();
        match result {
            Ok(rows) => {
                panel.rows = rows;
                panel.notice = None;
                if !was_updating {
                    panel.editor = Default::default();
                }
                if let Some((id, _)) = &panel.source
                    && !panel.rows.iter().any(|w| w.id == *id)
                {
                    panel.notice = Some("The originating workflow is unavailable.");
                }
                if let Some(target) = restore {
                    let keep = target == "workflows-refresh"
                        || panel.rows.iter().any(|workflow| {
                            format!("workflow-{}", workflow.id) == target
                                || format!("workflow-source-{}", workflow.id) == target
                                || raw_steps(&workflow.raw).iter().enumerate().any(|(i, s)| {
                                    non_empty(s, "id").is_some()
                                        && format!("workflow-run-{}-{i}", workflow.id) == target
                                })
                        });
                    if keep && target.starts_with("workflow-source-") {
                        tx.scroll_into_view(target.clone());
                    }
                    tx.focus(
                        if keep {
                            target
                        } else {
                            "workflows-refresh".into()
                        },
                        false,
                    );
                }
            }
            Err(message) => {
                if was_updating {
                    panel.editor.uncertain = true;
                }
                panel.rows.clear();
                panel.notice = Some(message);
                if was_updating || restore.is_some() {
                    tx.focus("workflows-refresh", false);
                }
            }
        }
        true
    }
}

fn raw_steps(row: &Value) -> &[Value] {
    row.get("steps").and_then(Value::as_array).unwrap_or(&[])
}

pub fn view(state: &State, base: El) -> El {
    let panel = &state.navigation.routines;
    let busy = panel.pending.is_some();
    let author_busy = panel.editor.pending();
    let uncertain = panel.editor.uncertain;
    let ink = Color::srgb(INK);
    let muted = Color::srgb(MUTED);
    let mut page = base
        .on_key_preview(|s: &mut State, event, tx| {
            if event.key == Key::Escape && event.mods == Mods::default() {
                if s.navigation.routines.editor.preediting() {
                    return false;
                }
                if s.navigation.routines.editor.open {
                    s.navigation.routines.editor.close(tx);
                } else if let Some(id) = s.navigation.routines.removing.take() {
                    tx.focus(format!("workflow-remove-{id}"), false);
                } else {
                    s.close_screen(tx);
                }
                true
            } else {
                false
            }
        })
        .child(
            row()
                .gap(8.)
                .child(button("workflows-back", "Back").on_press(State::close_screen))
                .child(
                    button("workflows-refresh", "Refresh")
                        .aria_off(busy || author_busy)
                        .on_press(|s: &mut State, tx: &mut Tx| {
                            if s.navigation.routines.pending.is_none()
                                && !s.navigation.routines.editor.pending()
                            {
                                s.request_routines(
                                    Action::Load,
                                    Some("workflows-refresh".into()),
                                    tx,
                                );
                            }
                        }),
                ),
        )
        .child(text("Workflows").font(TextStyle::new(19., 650.)).color(ink));
    if busy {
        let status = if panel.updating {
            "Updating workflow…"
        } else {
            "Loading workflows…"
        };
        page = page.child(text(status).key("workflows-status").color(muted));
    } else if let Some(message) = panel.notice {
        page = page.child(text(message).key("workflows-status").color(muted).wrap());
    } else if panel.rows.is_empty() {
        page = page.child(text("No workflows").key("workflows-status").color(muted));
    }
    let mut rows = col().gap(12.).w_full().child(authoring::view(state));
    for workflow in &panel.rows {
        let raw = workflow.raw.clone();
        let can_edit = authoring::editable(&raw);
        let id = workflow.id.clone();
        let key = format!("workflow-{id}");
        let paused = !workflow.paused;
        let action_label = if workflow.paused { "Resume" } else { "Pause" };
        let focus_key = key.clone();
        let status = if workflow.paused { "Paused" } else { "Enabled" };
        let title = match &panel.source {
            Some((source, step)) if source == &id => {
                // Removing a step clears its id on the task, so no id also means a removed step.
                let step = raw_steps(&raw)
                    .iter()
                    .position(|row| step.is_some() && non_empty(row, "id") == step.as_deref())
                    .map_or("Original step unavailable".into(), |index| {
                        format!("Step {}", index + 1)
                    });
                text(format!("{} · {step} · {status}", workflow.name))
                    .key(format!("workflow-source-{id}"))
                    .focusable(true)
            }
            _ => text(format!("{} · {status}", workflow.name)),
        };
        let mut item = col()
            .key(format!("workflow-row-{id}"))
            .gap(5.)
            .child(title.color(ink).wrap())
            .child(text(workflow.details.clone()).color(muted).wrap());
        let edit_raw = raw.clone();
        item = if can_edit {
            item.child(
                button(format!("workflow-edit-{id}"), "Edit workflow")
                    .aria_off(busy || author_busy || uncertain)
                    .on_press(move |s: &mut State, tx: &mut Tx| {
                        s.open_author(Some(edit_raw.clone()), tx)
                    }),
            )
        } else {
            item.child(
                text("Complex workflow (read-only here)")
                    .key(format!("workflow-readonly-{id}"))
                    .color(muted),
            )
        };
        for (i, step) in raw_steps(&workflow.raw).iter().enumerate() {
            if let Some(doc) = non_empty(step, "documentId") {
                let doc = doc.to_owned();
                item = item.child(
                    button(
                        format!("workflow-prompt-{id}-{i}"),
                        &format!("Step {} prompt document", i + 1),
                    )
                    .aria_off(busy || author_busy)
                    .on_press(move |s: &mut State, tx: &mut Tx| {
                        if !s.navigation.same_session(&s.status) {
                            s.suspend_screens();
                            tx.clear_text_selection();
                        } else if s.navigation.routines.pending.is_none()
                            && !s.navigation.routines.editor.pending()
                        {
                            s.go(Route::document(&doc), tx);
                        }
                    }),
                );
            }
            if let Some(sid) = string(step, "id").filter(|s| !s.trim().is_empty()) {
                let sid = sid.to_owned();
                let run_key = format!("workflow-run-{id}-{i}");
                let run_focus = run_key.clone();
                item = item.child(
                    button(run_key, &format!("Run step {}", i + 1))
                        .aria_off(busy || author_busy || uncertain)
                        .on_press(move |s: &mut State, tx: &mut Tx| {
                            s.request_routines(
                                Action::Run(sid.clone()),
                                Some(run_focus.clone()),
                                tx,
                            )
                        }),
                );
            }
        }
        let remove_id = id.clone();
        if panel.removing.as_ref() == Some(&id) {
            let cancel_id = id.clone();
            item = item
                .child(text("Remove this workflow?"))
                .child(
                    button(format!("workflow-confirm-remove-{id}"), "Confirm remove")
                        .aria_off(busy || author_busy || uncertain)
                        .on_press(move |s: &mut State, tx: &mut Tx| {
                            s.request_routines(
                                Action::Remove(remove_id.clone()),
                                Some("workflows-refresh".into()),
                                tx,
                            );
                        }),
                )
                .child(
                    button(format!("workflow-cancel-remove-{id}"), "Cancel remove").on_press(
                        move |s: &mut State, tx: &mut Tx| {
                            s.navigation.routines.removing = None;
                            tx.focus(format!("workflow-remove-{cancel_id}"), false);
                        },
                    ),
                );
        } else {
            item = item.child(
                button(format!("workflow-remove-{id}"), "Remove workflow")
                    .aria_off(busy || author_busy || uncertain)
                    .on_press(move |s: &mut State, tx: &mut Tx| {
                        if authoring::can_edit(s) {
                            s.navigation.routines.removing = Some(remove_id.clone());
                            tx.focus(format!("workflow-cancel-remove-{remove_id}"), false);
                        }
                    }),
            );
        }
        rows = rows.child(
            item.child(
                button(key, action_label)
                    .label(format!("{action_label} {}", workflow.name))
                    .aria_off(busy || author_busy || uncertain)
                    .on_press(move |s: &mut State, tx: &mut Tx| {
                        s.request_routines(
                            Action::Set(id.clone(), paused),
                            Some(focus_key.clone()),
                            tx,
                        );
                    }),
            ),
        );
    }
    page.child(
        col()
            .key("workflows-list")
            .grow(1.)
            .shrink()
            .w_full()
            .scroll(ScrollSpec::default())
            .child(rows),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        app::{Command, IDENTITY_CHANGED, Status, run},
        local::Connection,
    };
    use rune::{Env, KeyEvent, Runtime};
    use std::{
        fs,
        io::{Read, Write},
        net::TcpListener,
        os::unix::{fs::DirBuilderExt, net::UnixListener},
        path::PathBuf,
        sync::{
            Arc, Mutex,
            atomic::{AtomicUsize, Ordering},
            mpsc::{self, Sender},
        },
        thread,
        time::Duration,
    };

    const REAL_WORKFLOW: &str = r#"[{
        "id": "b333528a-1582-44d6-9d0e-b60f85d53dda",
        "teamId": "team-7111fa87-0d1d-4a61-9c09-b3006ec972e3",
        "name": "Check trial wording",
        "paused": true,
        "steps": [{
            "id": "2068d6ce-cbaa-42be-bff8-bf77b8e9211f",
            "who": {"type": "person", "userId": "20c0b9ec-457b-4965-93fc-ce57b78a2a22"},
            "event": null,
            "filter": null,
            "schedule": null,
            "nextRunAt": null,
            "prompt": "Check billing day.",
            "documentId": "a24becc7-39a1-4de3-88aa-06ab16d24cd8"
        }]
    }]"#;

    fn session(workspace: &str, user: &str, port: u16) -> Session {
        Session {
            link: Connection {
                workspace: workspace.into(),
                boot: "b".into(),
                endpoint: crate::local::Endpoint::Local(port),
                key: "secret".into(),
            },
            user: user.into(),
        }
    }

    fn state_with(status: Status, commands: Sender<Command>) -> State {
        State {
            look: Default::default(),
            lost: false,
            navigation: Default::default(),
            messages: Default::default(),
            profile: PathBuf::new(),
            status,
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
        }
    }

    fn focused_key(rt: &Runtime<State>) -> Option<String> {
        rt.elements()
            .into_iter()
            .find(|el| el.focused && !el.exiting)
            .and_then(|el| el.key)
    }

    fn read_http_request(stream: &mut std::net::TcpStream) -> String {
        let mut bytes = Vec::new();
        let mut buf = [0; 4096];
        loop {
            let n = stream.read(&mut buf).unwrap();
            if n == 0 {
                break;
            }
            bytes.extend_from_slice(&buf[..n]);
            if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                let headers = String::from_utf8_lossy(&bytes[..end]);
                let length = headers
                    .lines()
                    .find_map(|line| {
                        let (key, value) = line.split_once(':')?;
                        key.eq_ignore_ascii_case("content-length")
                            .then(|| value.trim().parse::<usize>().unwrap())
                    })
                    .unwrap_or(0);
                if bytes.len() >= end + 4 + length {
                    break;
                }
            }
        }
        String::from_utf8(bytes).unwrap()
    }

    fn write_http(stream: &mut std::net::TcpStream, status: &str, body: &str) {
        let _ = write!(
            stream,
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
    }

    #[test]
    fn run_and_remove_use_exact_wire_contract() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            for body in [r#"{"run":["s"]}"#, r#"{"remove":["w"]}"#] {
                let (mut stream, _) = listener.accept().unwrap();
                let req = read_http_request(&mut stream);
                assert!(
                    req.starts_with("POST /api/actions/edit_workflow ") && req.ends_with(body),
                    "{req}"
                );
                write_http(
                    &mut stream,
                    "200 OK",
                    if body.contains("run") {
                        r#"{"ok":true,"data":[{"id":"w","name":"Chain","paused":false,"steps":[{"id":"s","who":{"type":"person","userId":"u"}}]}]}"#
                    } else {
                        r#"{"ok":true,"data":[]}"#
                    },
                );
                let (mut stream, _) = listener.accept().unwrap();
                assert!(
                    read_http_request(&mut stream)
                        .starts_with("POST /api/actions/search_workflows ")
                );
                write_http(&mut stream, "200 OK", r#"{"ok":true,"data":[]}"#);
            }
        });
        let client =
            Client::with_config(rune_http::ClientConfig::new().proxy(rune_http::ProxyConfig::None));
        let session = session("ws", "u", port);
        assert_eq!(Action::Run("s".into()).run(&client, &session), Ok(vec![]));
        assert_eq!(
            Action::Remove("w".into()).run(&client, &session),
            Ok(vec![])
        );
        server.join().unwrap();
    }

    #[test]
    fn parses_real_action_shape_triggers_and_rejects_malformed() {
        let real = crate::local::json(REAL_WORKFLOW).unwrap();
        let rows = parse(&real).unwrap();
        assert_eq!(rows.len(), 1);
        assert!(rows[0].paused);
        assert_eq!(rows[0].name, "Check trial wording");
        assert!(rows[0].details.contains("Trigger: Manual"));
        assert!(
            rows[0]
                .details
                .contains("Person: 20c0b9ec-457b-4965-93fc-ce57b78a2a22")
        );
        assert!(rows[0].details.contains("Prompt: Check billing day."));

        let varied = crate::local::json(
            r#"[
                {"id":"w1","name":"Scheduled","paused":false,"steps":[
                    {"who":{"type":"program","program":"claude"},"event":null,"filter":null,"schedule":"0 9 * * 1","nextRunAt":"2026-12-28T09:00:00.000Z","prompt":""}
                ]},
                {"id":"w2","name":"Evented","paused":false,"steps":[
                    {"who":{"type":"agent","agentId":"mira"},"event":"task.changed","filter":{"state":"done","step":"s1"},"schedule":null,"nextRunAt":null,"prompt":"Review."}
                ]}
            ]"#,
        )
        .unwrap();
        let rows = parse(&varied).unwrap();
        assert!(rows[0].details.contains("Schedule: 0 9 * * 1"));
        assert!(
            rows[0]
                .details
                .contains("Next run: 2026-12-28T09:00:00.000Z")
        );
        assert!(!rows[0].details.contains("Manual"));
        assert!(rows[1].details.contains("Trigger: task.changed"));
        assert!(rows[1].details.contains("Filter: state=done, step=s1"));
        assert!(rows[1].details.contains("Agent: mira"));

        // Duplicate id and invalid who are rejected.
        let dup = crate::local::json(
            r#"[{"id":"w1","name":"A","paused":false,"steps":[]},{"id":"w1","name":"B","paused":false,"steps":[]}]"#,
        )
        .unwrap();
        assert!(parse(&dup).is_err());
        let bad_who = crate::local::json(
            r#"[{"id":"w1","name":"A","paused":false,"steps":[{"who":{"type":"unknown"}}]}]"#,
        )
        .unwrap();
        assert!(parse(&bad_who).is_err());
    }

    #[test]
    fn toggle_sends_single_write_blocks_repeats_and_restores_keyboard_focus() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let edit_hits = Arc::new(AtomicUsize::new(0));
        let edit_hits_srv = edit_hits.clone();
        let server = thread::spawn(move || {
            // 1. Initial load: paused = true
            let (mut stream, _) = listener.accept().unwrap();
            let req = read_http_request(&mut stream);
            assert!(req.starts_with("POST /api/actions/search_workflows "));
            assert!(req.ends_with("{}"), "{req}");
            write_http(
                &mut stream,
                "200 OK",
                &format!(r#"{{"ok":true,"data":{REAL_WORKFLOW}}}"#),
            );

            // 2. Resume write: edit_workflow -> search_workflows
            let (mut stream, _) = listener.accept().unwrap();
            let req = read_http_request(&mut stream);
            assert!(req.starts_with("POST /api/actions/edit_workflow "));
            assert!(
                req.ends_with(
                    r#"{"change":[{"id":"b333528a-1582-44d6-9d0e-b60f85d53dda","paused":false}]}"#
                ),
                "{req}"
            );
            edit_hits_srv.fetch_add(1, Ordering::SeqCst);
            let resumed = REAL_WORKFLOW.replace("\"paused\": true", "\"paused\": false");
            write_http(
                &mut stream,
                "200 OK",
                &format!(r#"{{"ok":true,"data":{resumed}}}"#),
            );

            let (mut stream, _) = listener.accept().unwrap();
            let req = read_http_request(&mut stream);
            assert!(req.starts_with("POST /api/actions/search_workflows "));
            write_http(
                &mut stream,
                "200 OK",
                &format!(r#"{{"ok":true,"data":{resumed}}}"#),
            );

            // 3. Failed pause write: 500 -> clears rows, forces refresh (no repeat write)
            let (mut stream, _) = listener.accept().unwrap();
            let req = read_http_request(&mut stream);
            assert!(req.starts_with("POST /api/actions/edit_workflow "));
            edit_hits_srv.fetch_add(1, Ordering::SeqCst);
            write_http(&mut stream, "500 Internal Server Error", "");

            // 4. Refresh after failure: read-only search_workflows
            let (mut stream, _) = listener.accept().unwrap();
            let req = read_http_request(&mut stream);
            assert!(req.starts_with("POST /api/actions/search_workflows "));
            write_http(
                &mut stream,
                "200 OK",
                &format!(r#"{{"ok":true,"data":{resumed}}}"#),
            );
        });

        let (commands, jobs) = mpsc::channel();
        let s1 = session("ws-1", "u-ada", port);
        let client =
            Client::with_config(rune_http::ClientConfig::new().proxy(rune_http::ProxyConfig::None));
        let mut rt = Runtime::new(
            state_with(Ok(s1.clone()), commands),
            crate::view,
            (720., 580.),
            Env::new(false, 2.),
        );
        rt.frame(1. / 60.);

        // Open Workflows from your page via keyboard (Space on you-workflows).
        rt.update(|s, tx| s.open_your_page(tx));
        rt.frame(1. / 60.);
        while jobs.try_recv().is_ok() {}
        rt.update(|_, tx| tx.focus("you-workflows", false));
        rt.frame(1. / 60.);
        let space = KeyEvent {
            key: Key::Text(" ".into()),
            mods: Mods::default(),
        };
        rt.key(space.clone());
        rt.key_up(space.clone());
        rt.frame(1. / 60.);
        assert_eq!(rt.state.navigation.destination, Destination::Workflows);
        assert_eq!(focused_key(&rt).as_deref(), Some("workflows-refresh"));

        let Command::Screen(_, load_job) = jobs.try_recv().unwrap() else {
            panic!()
        };
        load_job(&client, &s1, &|| true);
        rt.update(|state, tx| assert!(state.poll_screen(tx)));
        rt.frame(1. / 60.);

        // Focus workflow Resume button and double-press Space: only one write dispatches, focus stays put.
        let wf_key = "workflow-b333528a-1582-44d6-9d0e-b60f85d53dda";
        rt.update(|_, tx| tx.focus(wf_key, false));
        rt.frame(1. / 60.);
        assert_eq!(focused_key(&rt).as_deref(), Some(wf_key));
        rt.key(space.clone());
        rt.key_up(space.clone());
        rt.key(space.clone());
        rt.key_up(space.clone());
        rt.frame(1. / 60.);
        assert_eq!(focused_key(&rt).as_deref(), Some(wf_key));
        assert_eq!(rt.state.navigation.destination, Destination::Workflows);
        let Command::Screen(_, resume_job) = jobs.try_recv().unwrap() else {
            panic!()
        };
        assert!(jobs.try_recv().is_err());

        // Another Space while aria_disabled/in-flight is ignored too.
        rt.key(space.clone());
        rt.key_up(space.clone());
        rt.frame(1. / 60.);
        assert!(jobs.try_recv().is_err());

        resume_job(&client, &s1, &|| true);
        rt.update(|state, tx| assert!(state.poll_screen(tx)));
        rt.frame(1. / 60.);
        assert!(!rt.state.navigation.routines.rows[0].paused);
        assert_eq!(focused_key(&rt).as_deref(), Some(wf_key));

        // Failing write clears rows and focuses Refresh so user must read before retrying.
        rt.key(space.clone());
        rt.key_up(space.clone());
        rt.frame(1. / 60.);
        let Command::Screen(_, fail_job) = jobs.try_recv().unwrap() else {
            panic!()
        };
        fail_job(&client, &s1, &|| true);
        rt.update(|state, tx| assert!(state.poll_screen(tx)));
        rt.frame(1. / 60.);
        assert!(rt.state.navigation.routines.rows.is_empty());
        assert_eq!(rt.state.navigation.routines.notice, Some(ERROR));
        assert_eq!(focused_key(&rt).as_deref(), Some("workflows-refresh"));

        // Pressing Space on Refresh reloads via read-only search_workflows and keeps focus.
        rt.key(space.clone());
        rt.key_up(space.clone());
        rt.frame(1. / 60.);
        let Command::Screen(_, refresh_job) = jobs.try_recv().unwrap() else {
            panic!()
        };
        refresh_job(&client, &s1, &|| true);
        rt.update(|state, tx| assert!(state.poll_screen(tx)));
        rt.frame(1. / 60.);
        assert_eq!(rt.state.navigation.routines.rows.len(), 1);
        assert_eq!(focused_key(&rt).as_deref(), Some("workflows-refresh"));

        // Escape works even while a refresh is in flight, cancelling the queued job and restoring Home focus.
        rt.key(space.clone());
        rt.key_up(space);
        rt.frame(1. / 60.);
        let Command::Screen(_, cancelled_job) = jobs.try_recv().unwrap() else {
            panic!()
        };
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(1. / 60.);
        assert_eq!(rt.state.navigation.destination, Destination::Home);
        assert!(rt.state.navigation.routines.rows.is_empty());
        assert_eq!(focused_key(&rt).as_deref(), Some("you-people"));
        let verified_calls = AtomicUsize::new(0);
        cancelled_job(&client, &s1, &|| {
            verified_calls.fetch_add(1, Ordering::SeqCst);
            true
        });
        assert_eq!(verified_calls.load(Ordering::SeqCst), 0);

        server.join().unwrap();
        assert_eq!(edit_hits.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn author_selects_team_person_creates_edits_triggers_and_preserves_complex() {
        let multi = r#"{"id":"wf-multi","teamId":"t1","name":"Chain","paused":false,"steps":[{"id":"s1","who":{"type":"person","userId":"u"},"event":"task.created","filter":null,"schedule":null,"nextRunAt":null,"prompt":"One"},{"id":"s2","who":{"type":"person","userId":"u"},"event":"task.changed","filter":{"step":"s1"},"schedule":null,"nextRunAt":null,"prompt":"Two"}]}"#;
        let users = r#"{"ok":true,"data":[{"id":"u","name":"Ada","kind":"human","role":"founder","status":"active","teams":[{"id":"t1","name":"Core"}]},{"id":"u2","name":"Ben","kind":"human","role":"member","status":"active","teams":[{"id":"t2","name":"Other"}]},{"id":"a-off","name":"Off","kind":"ai","role":"agent","status":"inactive","teams":[{"id":"t1","name":"Core"}]}]}"#;
        let created = r#"{"id":"wf-new","teamId":"t1","name":"Triage","paused":false,"steps":[{"id":"sn1","who":{"userId":"u","type":"person"},"event":"task.created","filter":null,"schedule":null,"nextRunAt":null,"prompt":"Check"}]}"#;
        let edited = r#"{"id":"wf-new","teamId":"t1","name":"Triage","paused":false,"steps":[{"id":"sn1","who":{"type":"person","userId":"u"},"event":null,"filter":null,"schedule":"0 9 * * 1","nextRunAt":"2026-12-28T09:00:00.000Z","prompt":"Check"}]}"#;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let serve = |ep, body, st, resp: &str| {
                let (mut s, _) = listener.accept().unwrap();
                let req = read_http_request(&mut s);
                assert!(
                    req.starts_with(&format!("POST /api/actions/{ep} ")) && req.ends_with(body),
                    "{req}"
                );
                write_http(&mut s, st, resp);
            };
            let ok = |d: &str| format!(r#"{{"ok":true,"data":[{d}]}}"#);
            serve("search_workflows", "{}", "200 OK", &ok(multi));
            serve("search_users", "{}", "200 OK", users);
            serve(
                "edit_workflow",
                r#"{"add":[{"name":"Triage","steps":[{"who":{"type":"person","userId":"u"},"prompt":"Check","event":"task.created"}],"teamId":"t1"}]}"#,
                "200 OK",
                &ok(created),
            );
            serve("search_users", "{}", "200 OK", users);
            serve(
                "edit_workflow",
                r#"{"change":[{"name":"Triage","steps":[{"who":{"type":"person","userId":"u"},"prompt":"Check","id":"sn1","schedule":"0 9 * * 1"}],"id":"wf-new"}]}"#,
                "200 OK",
                &ok(edited),
            );
            serve("search_users", "{}", "200 OK", users);
            serve("edit_workflow", "", "500 Internal Server Error", "");
            serve(
                "search_workflows",
                "{}",
                "200 OK",
                &ok(&format!("{multi},{edited}")),
            );
            let wf1 = r#"{"id":"wf-1","teamId":"t1","name":"Build","paused":false,"steps":[{"id":"s1","who":{"type":"agent","agentId":"a-off"},"event":null,"filter":null,"schedule":null,"nextRunAt":null,"prompt":"Go","documentId":"doc-1"}]}"#;
            let wf_c = r#"{"id":"wf-1","teamId":"t1","name":"Build!","paused":false,"steps":[{"id":"s1","who":{"type":"person","userId":"u"},"event":null,"filter":null,"schedule":null,"nextRunAt":null,"prompt":"Go","documentId":"doc-1"},{"id":"s2","who":{"type":"person","userId":"u"},"event":"task.changed","filter":{"state":"review","step":"s1"},"schedule":null,"nextRunAt":null,"prompt":"Check","documentId":"doc-2"}]}"#;
            let wf_t = r#"{"id":"wf-1","teamId":"t1","name":"Build!","paused":false,"steps":[{"id":"s1","who":{"type":"person","userId":"u"},"event":null,"filter":null,"schedule":null,"nextRunAt":null,"prompt":"Go","documentId":"doc-1"}]}"#;
            serve("search_workflows", "{}", "200 OK", &ok(wf1));
            serve("edit_workflow", r#"{"run":["s1"]}"#, "200 OK", &ok(wf1));
            serve("search_workflows", "{}", "200 OK", &ok(wf1));
            serve(
                "edit_workflow",
                r#"{"run":["s1"]}"#,
                "500 Internal Server Error",
                "",
            );
            serve("search_workflows", "{}", "200 OK", &ok(wf1));
            serve("search_users", "{}", "200 OK", users);
            serve(
                "edit_workflow",
                r#"{"change":[{"name":"Build!","steps":[{"who":{"type":"person","userId":"u"},"prompt":"Go","id":"s1"},{"who":{"type":"person","userId":"u"},"prompt":"Check","event":"task.changed","filter":{"step":"s1","state":"review"}}],"id":"wf-1"}]}"#,
                "200 OK",
                &ok(wf_c),
            );
            serve("search_users", "{}", "200 OK", users);
            serve(
                "edit_workflow",
                r#"{"change":[{"name":"Build!","steps":[{"who":{"type":"person","userId":"u"},"prompt":"Go","id":"s1"}],"id":"wf-1"}]}"#,
                "200 OK",
                &ok(wf_t),
            );
            serve("edit_workflow", r#"{"remove":["wf-1"]}"#, "200 OK", &ok(""));
            serve("search_workflows", "{}", "200 OK", &ok(""));
        });
        let (commands, jobs) = mpsc::channel();
        let session = session("ws", "u", port);
        let client =
            Client::with_config(rune_http::ClientConfig::new().proxy(rune_http::ProxyConfig::None));
        let mut rt = Runtime::new(
            state_with(Ok(session.clone()), commands),
            crate::view,
            (720., 580.),
            Env::new(false, 2.),
        );
        let next = |rt: &mut Runtime<State>| {
            let Command::Screen(_, job) = jobs.recv_timeout(Duration::from_secs(2)).unwrap() else {
                panic!()
            };
            job(&client, &session, &|| true);
            rt.update(|s, tx| {
                s.poll_routines(tx);
            });
            rt.frame(1. / 60.);
        };
        let act = |rt: &mut Runtime<State>, k: Option<&str>, key: Key| {
            if let Some(k) = k {
                rt.update(|_, tx| tx.focus(k, false));
                rt.frame(1. / 60.);
            }
            let ev = KeyEvent {
                key,
                mods: Mods::default(),
            };
            rt.key(ev.clone());
            rt.key_up(ev);
            rt.frame(1. / 60.);
        };
        let has = |rt: &Runtime<State>, k: &str| {
            rt.elements()
                .iter()
                .any(|e| !e.exiting && e.key.as_deref() == Some(k))
        };

        rt.update(|s, tx| s.open_routines(tx));
        next(&mut rt);
        assert!(has(&rt, "workflow-edit-wf-multi") && !has(&rt, "workflow-readonly-wf-multi"));
        act(
            &mut rt,
            Some("workflow-remove-wf-multi"),
            Key::Text(" ".into()),
        );
        assert!(has(&rt, "workflow-confirm-remove-wf-multi"));
        assert!(jobs.try_recv().is_err());
        act(
            &mut rt,
            Some("workflow-cancel-remove-wf-multi"),
            Key::Text(" ".into()),
        );
        assert!(!has(&rt, "workflow-confirm-remove-wf-multi"));
        act(&mut rt, Some("workflow-new"), Key::Text(" ".into()));
        next(&mut rt);
        assert!(
            has(&rt, "author-team-t1")
                && !has(&rt, "author-team-t2")
                && has(&rt, "author-who-u")
                && !has(&rt, "author-who-a-off")
        );
        for (k, v) in [
            ("workflow-name", "Triage"),
            ("workflow-prompt", "Check"),
            ("trigger-1", " "),
            ("author-team-t1", " "),
            ("author-who-u", " "),
            ("workflow-save", " "),
        ] {
            act(&mut rt, Some(k), Key::Text(v.into()));
        }
        next(&mut rt);
        assert_eq!(rt.state.navigation.routines.rows.len(), 2);
        assert!(has(&rt, "workflow-edit-wf-multi") && has(&rt, "workflow-edit-wf-new"));

        act(&mut rt, Some("workflow-edit-wf-new"), Key::Text(" ".into()));
        next(&mut rt);
        assert!(has(&rt, "author-team-readonly") && !has(&rt, "author-team-t1"));
        for (k, v) in [
            ("trigger-3", " "),
            ("workflow-schedule", "0 9 * * 1"),
            ("workflow-save", " "),
        ] {
            act(&mut rt, Some(k), Key::Text(v.into()));
        }
        next(&mut rt);
        assert_eq!(rt.state.navigation.routines.rows.len(), 2);
        assert!(
            rt.state.navigation.routines.rows[1]
                .details
                .contains("Schedule: 0 9 * * 1")
        );

        act(&mut rt, Some("workflow-edit-wf-new"), Key::Text(" ".into()));
        next(&mut rt);
        act(&mut rt, Some("workflow-save"), Key::Text(" ".into()));
        next(&mut rt);
        act(&mut rt, None, Key::Escape);
        assert_eq!(rt.state.navigation.destination, Destination::Workflows);
        act(&mut rt, Some("workflow-new"), Key::Text(" ".into()));
        assert!(rt.state.navigation.routines.editor.uncertain && jobs.try_recv().is_err());
        act(&mut rt, Some("workflows-refresh"), Key::Text(" ".into()));
        next(&mut rt);
        assert!(!rt.state.navigation.routines.editor.uncertain && jobs.try_recv().is_err());

        // Run focus & failure -> uncertain, actor eligibility, chain append/edit/remove, Escape remove, prompt link.
        act(&mut rt, Some("workflows-refresh"), Key::Text(" ".into()));
        next(&mut rt);
        act(&mut rt, Some("workflow-run-wf-1-0"), Key::Text(" ".into()));
        next(&mut rt);
        assert_eq!(focused_key(&rt).as_deref(), Some("workflow-run-wf-1-0"));
        act(&mut rt, Some("workflow-run-wf-1-0"), Key::Text(" ".into()));
        next(&mut rt);
        assert!(
            rt.state.navigation.routines.editor.uncertain
                && focused_key(&rt).as_deref() == Some("workflows-refresh")
        );
        act(&mut rt, Some("workflows-refresh"), Key::Text(" ".into()));
        next(&mut rt);
        act(&mut rt, Some("workflow-edit-wf-1"), Key::Text(" ".into()));
        next(&mut rt);
        act(&mut rt, Some("workflow-save"), Key::Text(" ".into()));
        assert!(jobs.try_recv().is_err());
        act(&mut rt, Some("workflow-append"), Key::Text(" ".into()));
        assert_eq!(focused_key(&rt).as_deref(), Some("workflow-chain-prompt-0"));
        act(&mut rt, Some("chain-remove-0"), Key::Text(" ".into()));
        assert_eq!(focused_key(&rt).as_deref(), Some("workflow-append"));
        act(&mut rt, Some("workflow-append"), Key::Text(" ".into()));
        for (k, v) in [
            ("workflow-name", "!"),
            ("author-who-u", " "),
            ("chain-after-0-s1", " "),
            ("chain-state-0-review", " "),
            ("workflow-chain-prompt-0", "Check"),
            ("workflow-save", " "),
        ] {
            act(&mut rt, Some(k), Key::Text(v.into()));
        }
        next(&mut rt);
        assert_eq!(focused_key(&rt).as_deref(), Some("workflow-edit-wf-1"));
        act(&mut rt, Some("workflow-edit-wf-1"), Key::Text(" ".into()));
        next(&mut rt);
        act(&mut rt, Some("chain-remove-0"), Key::Text(" ".into()));
        act(&mut rt, Some("workflow-save"), Key::Text(" ".into()));
        next(&mut rt);
        act(&mut rt, Some("workflow-remove-wf-1"), Key::Text(" ".into()));
        assert_eq!(
            focused_key(&rt).as_deref(),
            Some("workflow-cancel-remove-wf-1")
        );
        act(&mut rt, None, Key::Escape);
        assert!(
            rt.state.navigation.destination == Destination::Workflows
                && focused_key(&rt).as_deref() == Some("workflow-remove-wf-1")
        );
        act(
            &mut rt,
            Some("workflow-prompt-wf-1-0"),
            Key::Text(" ".into()),
        );
        assert!(
            rt.state.navigation.destination == Destination::Knowledge
                && focused_key(&rt).as_deref() == Some("knowledge-close-doc")
                && jobs.try_recv().is_ok()
        );
        // And the read of where the document can move to.
        assert!(jobs.try_recv().is_ok());
        let saved = r#"[{"id":"wf-1","teamId":"t1","name":"Build!","paused":false,"steps":[{"id":"s1","who":{"type":"person","userId":"u"},"event":null,"filter":null,"schedule":null,"nextRunAt":null,"prompt":"Go","documentId":"doc-1"}]}]"#;
        rt.update(|s, tx| {
            s.open_destination(Destination::Workflows, "workflows-refresh", tx);
            s.navigation.routines.rows = parse(&crate::local::json(saved).unwrap()).unwrap();
        });
        rt.frame(1. / 60.);
        act(&mut rt, Some("workflow-remove-wf-1"), Key::Text(" ".into()));
        act(
            &mut rt,
            Some("workflow-confirm-remove-wf-1"),
            Key::Text(" ".into()),
        );
        next(&mut rt);
        assert!(
            rt.state.navigation.routines.rows.is_empty()
                && focused_key(&rt).as_deref() == Some("workflows-refresh")
        );
        server.join().unwrap();
    }

    #[test]
    fn identity_change_blocks_write_and_clears_screen_state() {
        const ID: &str = "5da661a5-412b-4ce3-b486-d8ca0bfba719";
        let profile = PathBuf::from(format!("/tmp/hi-wf-{}", std::process::id()));
        let _ = fs::remove_dir_all(&profile);
        fs::DirBuilder::new().mode(0o700).create(&profile).unwrap();
        fs::write(profile.join("workspace-id"), ID).unwrap();
        fs::write(profile.join("key"), "worker-key").unwrap();
        let _host = UnixListener::bind(profile.join("host.sock")).unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        fs::write(
            profile.join("connection.json"),
            format!(r#"{{"workspaceId":"{ID}","bootId":"{ID}","protocol":1,"port":{port}}}"#),
        )
        .unwrap();

        let user = Arc::new(Mutex::new("u-ada".to_owned()));
        let edit_hits = Arc::new(AtomicUsize::new(0));
        let (u_srv, hits_srv) = (user.clone(), edit_hits.clone());
        thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let req = read_http_request(&mut stream);
                if req.starts_with("GET /api/health/auth") {
                    let body =
                        format!(r#"{{"status":"ok","userId":"{}"}}"#, *u_srv.lock().unwrap());
                    write_http(&mut stream, "200 OK", &body);
                } else if req.starts_with("POST /api/actions/edit_workflow") {
                    hits_srv.fetch_add(1, Ordering::SeqCst);
                    write_http(&mut stream, "500 Internal Server Error", "");
                }
            }
        });

        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (upd_tx, upd_rx) = mpsc::channel();
        let worker = {
            let p = profile.clone();
            thread::spawn(move || run(p, cmd_rx, upd_tx, || {}))
        };

        let (status, _, _) = upd_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        let s1 = status.expect("connected session");

        // Identity changes on the server before edit_workflow runs: write must never hit server.
        *user.lock().unwrap() = "u-other".into();
        let pending = navigation::dispatch(&cmd_tx, &s1, Action::Set("wf-1".into(), true)).unwrap();
        assert!(
            pending
                .recv_timeout(Duration::from_secs(3))
                .unwrap()
                .is_err()
        );
        assert_eq!(edit_hits.load(Ordering::SeqCst), 0);

        // UI state cleanup via poll_routines and main::poll on identity change.
        let (commands, jobs) = mpsc::channel();
        let mut rt = Runtime::new(
            state_with(Ok(s1.clone()), commands),
            crate::view,
            (720., 580.),
            Env::new(false, 2.),
        );
        rt.frame(1. / 60.);
        rt.update(|state, tx| state.open_routines(tx));
        let Command::Screen(_, old_job) = jobs.try_recv().unwrap() else {
            panic!()
        };
        rt.state.status = Ok(session("ws-1", "u-other", port));
        rt.update(|state, tx| assert!(state.poll_routines(tx)));
        assert_eq!(rt.state.navigation.destination, Destination::Home);
        assert!(rt.state.navigation.routines.pending.is_none());
        old_job(&Client::new(), &s1, &|| true);
        assert!(rt.state.navigation.routines.rows.is_empty());

        let (status_tx, status_rx) = mpsc::channel();
        rt.state.status = Ok(s1);
        rt.state.updates = Some(status_rx);
        rt.update(|state, tx| state.open_routines(tx));
        status_tx
            .send((Err(IDENTITY_CHANGED), None, false))
            .unwrap();
        rt.update(|state, tx| assert!(crate::poll(state, 1. / 60., tx)));
        assert_eq!(rt.state.navigation.destination, Destination::Home);
        assert!(rt.state.navigation.routines.pending.is_none());

        drop(cmd_tx);
        drop(upd_rx);
        worker.join().unwrap();
        let _ = fs::remove_dir_all(profile);
    }
}
