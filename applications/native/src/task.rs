use crate::{
    State,
    app::{Command, Session},
    draft::Record,
    reader::button,
    task_api::{self, Failure, NewTask, Program, Status, Task, Team},
};
use rune::{El, ScrollSpec, TextEdit, Tx, col, row, text};
use std::{
    path::Path,
    sync::mpsc::{self, Receiver, Sender, TryRecvError},
};

pub enum Request {
    List(Option<String>),
    Open(String),
    Create(Submission),
    Dismiss,
    ThreadHistory,
    History(String),
    Stop(String),
    Start(String, bool, Program),
    Documents(Option<String>),
}

pub enum Output {
    List {
        teams: Result<Vec<Team>, Failure>,
        programs: (Vec<Program>, Option<&'static str>),
        tasks: Result<Vec<Task>, Failure>,
        uncertain: Result<Option<String>, Failure>,
        detail: Option<Result<Status, Failure>>,
    },
    Open(Status),
    ThreadHistory(Vec<crate::history::Entry>),
    History(Vec<crate::history::Entry>),
    Stopped,
    Started(Task),
    Created(Task),
    Uncertain(String),
    Dismissed,
    Documents(Vec<task_api::Document>),
}

pub type Reply = Sender<Result<Output, Failure>>;

#[derive(Clone)]
pub struct Submission {
    key: crate::transport::WriteKey,
    team: String,
    program: Program,
    title: String,
    brief: String,
    criterion: String,
}

impl Submission {
    fn record(&self) -> String {
        format!(
            "Title: {}\nTeam: {}\nProgram: {}\nBrief: {}\nDone when: {}",
            self.title,
            self.team,
            self.program.key(),
            self.brief,
            self.criterion
        )
    }
}

impl Request {
    pub(crate) fn is_mutation(&self) -> bool {
        matches!(self, Self::Stop(_) | Self::Start(..))
    }

    pub fn run(self, profile: &Path, session: &Session, thread: &str) -> Result<Output, Failure> {
        let scope = session.scope(&format!("task-creation:{thread}"));
        let link = &session.link;
        let pending = || {
            scope
                .load(profile)
                .map(|record| record.map(|record| record.text))
                .map_err(|_| Failure::Unavailable)
        };
        match self {
            Self::ThreadHistory => {
                crate::history::load_thread(link, thread).map(Output::ThreadHistory)
            }
            Self::History(id) => crate::history::load(link, &id).map(Output::History),
            Self::Stop(id) => crate::history::stop(link, &id).map(|()| Output::Stopped),
            Self::Start(id, accept, program) => {
                crate::history::start(link, thread, &id, accept, program).map(Output::Started)
            }
            Self::Documents(selected) => {
                task_api::documents(link, thread, selected.as_deref()).map(Output::Documents)
            }
            Self::List(selected) => Ok(Output::List {
                teams: task_api::teams(link),
                programs: task_api::local_programs(profile),
                tasks: task_api::list(link, thread),
                uncertain: pending(),
                detail: selected.map(|id| task_api::status(link, thread, &id)),
            }),
            Self::Open(id) => task_api::status(link, thread, &id).map(Output::Open),
            Self::Dismiss => scope
                .clear(profile)
                .map(|()| Output::Dismissed)
                .map_err(|_| Failure::Unavailable),
            Self::Create(input) => {
                // Only the form that made the unconfirmed attempt can repeat it safely.
                let key = Some(input.key.as_str().to_owned());
                if let Some(record) = scope.load(profile).map_err(|_| Failure::Unavailable)?
                    && record.key != key
                {
                    return Ok(Output::Uncertain(record.text));
                }
                let record = Record {
                    text: input.record(),
                    key,
                };
                scope
                    .save(profile, &record)
                    .map_err(|_| Failure::Unavailable)?;
                let result = input.key.write(|| {
                    task_api::create(
                        link,
                        NewTask {
                            thread_id: thread,
                            team_id: &input.team,
                            program: input.program,
                            title: &input.title,
                            brief: &input.brief,
                            criterion: &input.criterion,
                        },
                    )
                });
                match result {
                    Err(Failure::Unknown) => Ok(Output::Uncertain(record.text)),
                    result => {
                        if scope.clear(profile).is_err() {
                            return Ok(Output::Uncertain(record.text));
                        }
                        result.map(Output::Created)
                    }
                }
            }
        }
    }
}

#[derive(Default)]
pub struct Panel {
    key: crate::transport::WriteKey,
    thread: Option<String>,
    pending: Option<Receiver<Result<Output, Failure>>>,
    documents_pending: Option<(Option<String>, Receiver<Result<Output, Failure>>)>,
    /// What the last create sent. Trying again sends exactly this.
    sent: Option<Submission>,
    uncertain: Option<String>,
    confirm_dismiss: bool,
    tasks_loaded: bool,
    storage_ready: bool,
    teams: Vec<Team>,
    programs: Vec<Program>,
    program_notice: Option<&'static str>,
    team: usize,
    program: usize,
    title: TextEdit,
    brief: TextEdit,
    criterion: TextEdit,
    tasks: Vec<Task>,
    documents: Vec<task_api::Document>,
    documents_loaded: bool,
    documents_notice: Option<&'static str>,
    selected: Option<String>,
    detail: Option<Status>,
    thread_history: Vec<crate::history::Entry>,
    thread_history_loaded: bool,
    history: Vec<crate::history::Entry>,
    history_loaded: bool,
    mutation_uncertain: bool,
    notice: Option<&'static str>,
}

impl Panel {
    pub fn is_open(&self) -> bool {
        self.thread.is_some()
    }

    fn input(&self) -> Option<Submission> {
        let [title, brief, criterion] = [&self.title, &self.brief, &self.criterion];
        if self.pending.is_some()
            || self.uncertain.is_some()
            || !self.storage_ready
            || [title, brief, criterion]
                .iter()
                .any(|edit| edit.preedit().is_some() || edit.text.trim().is_empty())
        {
            return None;
        }
        Some(Submission {
            key: self.key.clone(),
            team: self.teams.get(self.team)?.id.clone(),
            program: *self.programs.get(self.program)?,
            title: title.text.trim().into(),
            brief: brief.text.trim().into(),
            criterion: criterion.text.trim().into(),
        })
    }
}

impl State {
    pub fn open_tasks(&mut self, thread: String, tx: &mut Tx) {
        if self.tasks.thread.as_deref() != Some(&thread) {
            self.tasks = Panel {
                thread: Some(thread),
                ..Panel::default()
            };
        }
        self.task_request(Request::List(None));
        tx.focus("task-back", false);
    }

    pub fn close_tasks(&mut self, tx: &mut Tx) {
        self.tasks = Panel::default();
        tx.focus("thread-tasks", false);
    }

    pub fn steer_in_conversation(&mut self, tx: &mut Tx) {
        self.tasks = Panel::default();
        if self.reader.can_compose() && self.composer.can_focus_draft() {
            tx.focus("message-draft", false);
        } else {
            tx.focus("thread-tasks", false);
        }
    }

    fn task_request(&mut self, request: Request) {
        let (Ok(session), Some(tx), Some(thread)) =
            (&self.status, &self.commands, &self.tasks.thread)
        else {
            return;
        };
        if self.tasks.pending.is_some() || !self.reader.is_thread(thread) {
            return;
        }
        let (reply, rx) = mpsc::channel();
        if tx
            .send(Command::Task(
                session.clone(),
                thread.clone(),
                request,
                reply,
            ))
            .is_ok()
        {
            self.tasks.pending = Some(rx);
            self.tasks.notice = None;
        }
    }

    fn documents_request(&mut self, selected: Option<String>) {
        let (Ok(session), Some(tx), Some(thread)) =
            (&self.status, &self.commands, &self.tasks.thread)
        else {
            return;
        };
        if self.tasks.documents_pending.is_some() || !self.reader.is_thread(thread) {
            return;
        }
        let (reply, rx) = mpsc::channel();
        if tx
            .send(Command::Task(
                session.clone(),
                thread.clone(),
                Request::Documents(selected.clone()),
                reply,
            ))
            .is_ok()
        {
            self.tasks.documents.clear();
            self.tasks.documents_loaded = false;
            self.tasks.documents_notice = None;
            self.tasks.documents_pending = Some((selected, rx));
        } else {
            self.tasks.documents.clear();
            self.tasks.documents_loaded = false;
            self.tasks.documents_notice =
                Some("Could not load documents. Retry to check access or connection.");
        }
    }

    pub fn poll_tasks(&mut self) -> bool {
        if let Some(thread) = &self.tasks.thread
            && !self.reader.is_thread(thread)
        {
            self.tasks = Panel::default();
            return true;
        }
        let mut changed = false;
        if let Some(result) = match self
            .tasks
            .documents_pending
            .as_ref()
            .map(|(_, rx)| rx.try_recv())
        {
            Some(Ok(result)) => Some(result),
            Some(Err(TryRecvError::Disconnected)) => Some(Err(Failure::Unavailable)),
            _ => None,
        } {
            let (selected, _) = self.tasks.documents_pending.take().unwrap();
            let panel = &mut self.tasks;
            match result {
                Ok(Output::Documents(documents)) => {
                    panel.documents_loaded = true;
                    panel.documents_notice = selected.as_deref().and_then(|id| {
                        match documents.iter().find(|doc| doc.id == id) {
                            None => Some("That document is no longer in this conversation."),
                            Some(doc) if doc.format != "markdown" => Some(
                                "That document is not plain Markdown and cannot be inspected here.",
                            ),
                            Some(_) => None,
                        }
                    });
                    panel.documents = documents;
                }
                Err(Failure::Rejected | Failure::InvalidInput) => {
                    panel.documents.clear();
                    panel.documents_loaded = false;
                    panel.documents_notice =
                        Some("Workspace declined the document request. Retry to check access.");
                }
                _ => {
                    panel.documents.clear();
                    panel.documents_loaded = false;
                    panel.documents_notice =
                        Some("Could not load documents. Retry to check access or connection.");
                }
            }
            changed = true;
        }
        let result = match self.tasks.pending.as_ref().map(Receiver::try_recv) {
            Some(Ok(result)) => result,
            Some(Err(TryRecvError::Disconnected)) => Err(Failure::Unavailable),
            _ => return changed,
        };
        let panel = &mut self.tasks;
        panel.pending = None;
        match result {
            Ok(Output::List {
                teams,
                programs,
                tasks,
                uncertain,
                detail,
            }) => {
                panel.mutation_uncertain = false;
                clear_histories(panel);
                panel.confirm_dismiss = false;
                let team = panel.teams.get(panel.team).map(|team| team.id.clone());
                let program = panel.programs.get(panel.program).copied();
                panel.teams = teams.unwrap_or_default();
                (panel.programs, panel.program_notice) = programs;
                panel.team = panel
                    .teams
                    .iter()
                    .position(|row| Some(&row.id) == team.as_ref())
                    .unwrap_or(0);
                panel.program = panel
                    .programs
                    .iter()
                    .position(|row| Some(*row) == program)
                    .unwrap_or(0);
                panel.tasks_loaded = tasks.is_ok();
                if let Ok(tasks) = tasks {
                    panel.tasks = tasks;
                } else {
                    panel.tasks.clear();
                    panel.notice = Some("Could not load tasks.");
                }
                if let Some(detail) = detail {
                    panel.detail = detail.ok();
                    if panel.detail.is_none() {
                        panel.selected = None;
                    }
                }
                panel.storage_ready = uncertain.is_ok();
                match uncertain {
                    Ok(record) => panel.uncertain = record,
                    Err(_) => {
                        panel.notice = Some(
                            "Could not check saved task requests. Refresh before creating a task.",
                        )
                    }
                }
            }
            Ok(Output::ThreadHistory(entries)) => {
                panel.thread_history = entries;
                panel.thread_history_loaded = true;
            }
            Ok(Output::History(entries)) => {
                panel.history = entries;
                panel.history_loaded = true;
            }
            Ok(Output::Stopped) => {
                clear_histories(panel);
                panel.notice =
                    Some("Stop requested. Reload sessions or refresh to check when it ends.");
            }
            Ok(Output::Started(task)) => {
                sync_task(panel, &task);
                if panel.detail.as_ref().is_some_and(|d| d.task.id == task.id) {
                    panel.detail = Some(Status {
                        active_run_owner: true,
                        task,
                        latest_session: Ok(None),
                    });
                }
                clear_histories(panel);
                panel.notice = Some("Run started. Reload sessions or refresh to check pickup.");
            }
            Ok(Output::Documents(_)) => {}
            Ok(Output::Open(status)) => {
                sync_task(panel, &status.task);
                panel.history.clear();
                panel.history_loaded = false;
                panel.detail = Some(status);
            }
            Ok(Output::Created(task)) => {
                let id = task.id.clone();
                panel.uncertain = None;
                panel.sent = None;
                panel.key = Default::default();
                panel.title = TextEdit::default();
                panel.brief = TextEdit::default();
                panel.criterion = TextEdit::default();
                panel.tasks.retain(|row| row.id != id);
                panel.tasks.insert(0, task);
                panel.selected = Some(id.clone());
                self.task_request(Request::Open(id));
            }
            Ok(Output::Uncertain(record)) => {
                panel.uncertain = Some(record);
                panel.confirm_dismiss = false;
                let selected = panel.selected.clone();
                self.task_request(Request::List(selected));
            }
            Ok(Output::Dismissed) => {
                panel.uncertain = None;
                panel.sent = None;
                panel.key = Default::default();
                panel.confirm_dismiss = false;
                panel.storage_ready = true;
            }
            Err(Failure::Rejected | Failure::InvalidInput) => {
                panel.notice = Some("Workspace declined the request. Check the fields or refresh.");
            }
            Err(Failure::Unknown) => {
                panel.mutation_uncertain = true;
                clear_histories(panel);
                panel.notice = Some("Could not confirm the action. Refresh before trying again.");
            }
            Err(_) => {
                clear_histories(panel);
                panel.storage_ready = false;
                panel.detail = None;
                panel.notice =
                    Some("Could not complete the request. Refresh before creating a task.");
            }
        }
        true
    }
}

fn clear_histories(panel: &mut Panel) {
    panel.history.clear();
    panel.history_loaded = false;
    panel.thread_history.clear();
    panel.thread_history_loaded = false;
}

fn sync_task(panel: &mut Panel, task: &Task) {
    if let Some(row) = panel.tasks.iter_mut().find(|row| row.id == task.id) {
        row.state.clone_from(&task.state);
        row.title.clone_from(&task.title);
        row.owner_id.clone_from(&task.owner_id);
        row.paused.clone_from(&task.paused);
        row.need.clone_from(&task.need);
        row.review_message_id.clone_from(&task.review_message_id);
    }
}

fn can_start(task: &Task) -> bool {
    task.paused.is_none()
        && matches!(
            task.state.as_str(),
            "proposed" | "hold" | "accepted" | "in_progress"
        )
}

fn stop_session(s: &mut State, id: String) {
    if s.tasks.pending.is_none() && !s.tasks.mutation_uncertain {
        s.task_request(Request::Stop(id));
    }
}

pub(crate) fn session_rows(
    mut body: El,
    entries: &[crate::history::Entry],
    loaded: bool,
    empty: &'static str,
    prefix: &'static str,
    disabled: bool,
    stop: impl Fn(&mut State, String) + Clone + 'static,
) -> El {
    if loaded && entries.is_empty() {
        body = body.child(label(empty));
    }
    if entries.len() == crate::history::LIMIT {
        body = body.child(label("Showing up to 40 sessions."));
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
                button(format!("{prefix}{id}"), "Stop session")
                    .disabled(disabled)
                    .focusable(!disabled)
                    .on_press(move |s: &mut State| {
                        stop(s, id.clone());
                    }),
            );
        }
    }
    body
}

fn task_label(task: &Task) -> &str {
    match (task.state.as_str(), task.need.as_deref()) {
        ("done", _) => "Finished",
        ("killed", _) => "Killed",
        (_, Some("input")) => "Waiting for input",
        ("review", _) | (_, Some("review")) => "Waiting for review",
        ("blocked", _) | (_, Some("stuck")) => "Blocked",
        ("accepted", _) if task.owner_id.is_some() => "Assigned · pickup unconfirmed",
        ("accepted", _) => "Queued",
        ("in_progress", _) => "In progress",
        ("hold", _) => "On hold",
        ("proposed", _) => "Proposed",
        (state, _) => state,
    }
}

fn label(value: impl Into<String>) -> El {
    text(value.into()).color(rune::Color::srgb(0x282622)).wrap()
}

fn facts(task: &Task) -> El {
    col()
        .gap(5.)
        .child(label(task.title.clone()))
        .child(label(task_label(task).to_owned()))
}

fn evidence(status: &Status) -> El {
    let mut body = col().gap(5.).child(label("Latest reported session"));
    match &status.latest_session {
        Ok(Some(session)) => {
            body = body.child(label(session.state.clone()));
            for (name, value) in [
                ("Outcome", &session.outcome),
                ("Queued", &session.queued_at),
                ("Started", &session.started_at),
                ("Ended", &session.ended_at),
                ("Failure", &session.failure_reason),
            ] {
                if let Some(value) = value {
                    body = body.child(label(format!("{name}: {value}")));
                }
            }
        }
        Ok(None) => body = body.child(label("No session reported.")),
        Err(_) => body = body.child(label("Session unavailable.")),
    }
    body
}

pub fn view(state: &State, base: El) -> El {
    let panel = &state.tasks;
    let busy = panel.pending.is_some();
    let documents_busy = panel.documents_pending.is_some();
    let controls = row()
        .gap(8.)
        .child(
            button("task-back", "Back to conversation")
                .on_press(|s: &mut State, tx: &mut Tx| s.close_tasks(tx)),
        )
        .child(button("task-refresh", "Refresh").on_press(|s: &mut State| {
            let selected = s.tasks.selected.clone();
            s.task_request(Request::List(selected));
        }));
    let mut body = col()
        .gap(8.)
        .w_full()
        .child(label("Thread tasks and documents").font(rune::TextStyle::new(16., 600.)));
    if let Some(notice) = panel.notice {
        body = body.child(label(notice));
    }
    if busy {
        body = body.child(label("Working…"));
    }
    body = body.child(
        button(
            "thread-documents",
            "Load / refresh documents and artifacts (up to 20)",
        )
        .disabled(documents_busy)
        .focusable(!documents_busy)
        .on_press(|s: &mut State| {
            s.documents_request(None);
        }),
    );
    if let Some(notice) = panel.documents_notice {
        body = body.child(label(notice));
    }
    if documents_busy {
        body = body.child(label("Loading documents…"));
    }
    if panel.documents_loaded && panel.documents.is_empty() {
        body = body.child(label("No thread documents found."));
    }
    if panel.documents.len() == task_api::DOCUMENT_LIMIT {
        body = body.child(label("Showing up to 20 documents."));
    }
    for document in &panel.documents {
        let id = document.id.clone();
        body = body.child(label(format!(
            "{} · {} · {}",
            document.title, document.status, document.format
        )));
        if document.format == "markdown" {
            let inspect_id = id.clone();
            body = body.child(
                button(format!("document-{id}"), "Inspect plain Markdown")
                    .disabled(documents_busy)
                    .focusable(!documents_busy)
                    .on_press(move |s: &mut State| {
                        s.documents_request(Some(inspect_id.clone()));
                    }),
            );
            if let Some(markdown) = &document.body {
                let display = if markdown.is_empty() {
                    "(Empty document.)"
                } else {
                    markdown.as_str()
                };
                body = body.child(
                    text(display.to_owned())
                        .key(format!("document-body-{id}"))
                        .selectable(true)
                        .w_full()
                        .wrap()
                        .color(rune::Color::srgb(0x282622)),
                );
                if document.truncated {
                    body = body.child(label("Document preview truncated at 16,384 characters."));
                }
            }
        } else {
            body = body.child(label(
                "Metadata only. This format cannot be inspected here.",
            ));
        }
    }
    let mutate_disabled = busy || panel.mutation_uncertain;
    body = session_rows(
        body.child(
            button("thread-history", "Thread sessions (up to 40)")
                .disabled(busy)
                .focusable(!busy)
                .on_press(|s: &mut State| {
                    if s.tasks.pending.is_none() {
                        s.task_request(Request::ThreadHistory);
                    }
                }),
        ),
        &panel.thread_history,
        panel.thread_history_loaded,
        "No thread sessions found.",
        "thread-stop-",
        mutate_disabled,
        stop_session,
    );
    for task in &panel.tasks {
        let id = task.id.clone();
        body = body.child(
            button(
                format!("task-{id}"),
                &format!("{} · {}", task.title, task_label(task)),
            )
            .on_press(move |s: &mut State| {
                if s.tasks.pending.is_none() {
                    s.tasks.detail = None;
                    s.tasks.history.clear();
                    s.tasks.history_loaded = false;
                    s.tasks.selected = Some(id.clone());
                    s.task_request(Request::Open(id.clone()));
                }
            }),
        );
    }
    if let Some(status) = &panel.detail {
        body = body.child(facts(&status.task)).child(evidence(status));
        let id = status.task.id.clone();
        body = body.child(
            button("task-history", "Session history (up to 40)")
                .disabled(busy)
                .focusable(!busy)
                .on_press(move |s: &mut State| {
                    if s.tasks.pending.is_none() {
                        s.task_request(Request::History(id.clone()));
                    }
                }),
        );
        body = body.child(
            button("task-steer", "Steer in conversation")
                .on_press(|s: &mut State, tx: &mut Tx| s.steer_in_conversation(tx)),
        );
        if !status.active_run_owner
            && can_start(&status.task)
            && let Some(program) = panel.programs.get(panel.program).copied()
        {
            let id = status.task.id.clone();
            let accept = matches!(status.task.state.as_str(), "proposed" | "hold");
            body = body.child(
                button("task-start", &format!("Start run · {}", program.key()))
                    .disabled(mutate_disabled)
                    .focusable(!mutate_disabled)
                    .on_press(move |s: &mut State| {
                        if s.tasks.pending.is_none() && !s.tasks.mutation_uncertain {
                            s.task_request(Request::Start(id.clone(), accept, program));
                        }
                    }),
            );
        }
        body = session_rows(
            body,
            &panel.history,
            panel.history_loaded,
            "No sessions found for this task.",
            "stop-",
            mutate_disabled,
            stop_session,
        );
    }
    if let Some(record) = &panel.uncertain {
        body = body
            .child(label(
                "Task creation could not be confirmed. Try again. It won’t be created twice.",
            ))
            .child(label(record.clone()));
        if let Some(sent) = panel.sent.clone() {
            body = body.child(
                button("task-retry", "Try again")
                    .disabled(busy)
                    .focusable(!busy)
                    .on_press(move |s: &mut State| {
                        s.task_request(Request::Create(sent.clone()));
                        if s.tasks.pending.is_some() {
                            s.tasks.uncertain = None;
                        }
                    }),
            );
        }
        if panel.tasks_loaded {
            let title = if panel.confirm_dismiss {
                "Clear saved attempt"
            } else {
                "I checked the tasks…"
            };
            body = body.child(
                button("task-dismiss", title)
                    .disabled(busy)
                    .focusable(!busy)
                    .on_press(|s: &mut State| {
                        if s.tasks.pending.is_some() || !s.tasks.tasks_loaded {
                            return;
                        }
                        if s.tasks.confirm_dismiss {
                            s.task_request(Request::Dismiss);
                        } else {
                            s.tasks.confirm_dismiss = true;
                            s.tasks.notice = Some(
                                "Clearing removes the saved note only and does not create a task.",
                            );
                        }
                    }),
            );
        }
    } else if panel.storage_ready {
        body = body.child(label("Create task").font(rune::TextStyle::new(16., 600.)));
        match panel.teams.get(panel.team) {
            Some(team) => {
                body = body.child(
                    button("task-team", &format!("Team: {}", team.name)).on_press(
                        |s: &mut State| {
                            if !s.tasks.teams.is_empty() {
                                s.tasks.team = (s.tasks.team + 1) % s.tasks.teams.len();
                            }
                        },
                    ),
                );
            }
            None => body = body.child(label("No team available.")),
        }
        if let Some(notice) = panel.program_notice {
            body = body.child(label(notice));
        }
        match panel.programs.get(panel.program) {
            Some(program) => {
                body = body.child(
                    button("task-program", &format!("Program: {}", program.key())).on_press(
                        |s: &mut State| {
                            if !s.tasks.programs.is_empty() {
                                s.tasks.program = (s.tasks.program + 1) % s.tasks.programs.len();
                            }
                        },
                    ),
                );
            }
            None => {}
        }
        body = body
            .child(
                crate::field(&panel.title, "task-title", "Title").on_edit_opt(|s: &mut State| {
                    s.tasks.pending.is_none().then_some(&mut s.tasks.title)
                }),
            )
            .child(
                crate::field(&panel.brief, "task-brief", "Brief").on_edit_opt(|s: &mut State| {
                    s.tasks.pending.is_none().then_some(&mut s.tasks.brief)
                }),
            )
            .child(
                crate::field(&panel.criterion, "task-criterion", "Done when").on_edit_opt(
                    |s: &mut State| s.tasks.pending.is_none().then_some(&mut s.tasks.criterion),
                ),
            )
            .child(
                button("task-create", "Create and assign")
                    .disabled(panel.input().is_none())
                    .focusable(panel.input().is_some())
                    .on_press(|s: &mut State| {
                        if let Some(input) = s.tasks.input() {
                            s.tasks.sent = Some(input.clone());
                            s.task_request(Request::Create(input));
                        }
                    }),
            );
    }
    base.child(controls).child(
        col()
            .grow(1.)
            .shrink()
            .scroll(ScrollSpec::default())
            .child(body),
    )
}

#[cfg(test)]
#[path = "task_tests.rs"]
mod tests;
