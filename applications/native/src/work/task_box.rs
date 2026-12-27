//! Shift.tsx `TaskBox`: the buttons, the facts and everything attached to the picked part, and the
//! changes its buttons make.
use super::{Open, rows, task_page};
use crate::design::{
    controls::{self, Kind, Size},
    icons, marks, page,
};
use crate::route::{AppRef, Route};
use crate::sidebar_lists::{Paused, short_name};
use crate::{
    State,
    app::Session,
    navigation::{self, Pending, Request},
    reader::{object, string},
    sidebar_data::{paused, task_state},
};
use hyperidle_domain::{app_page, transitions::TaskState};
use rune::{El, Tx};
use rune_http::{Client, Request as HttpRequest};
use rune_json::Value;
use std::{collections::HashSet, time::Duration};

/// What a button changes, which says what follows the answer.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Change {
    Task,
    Session,
    Follow,
}

/// The server's answer: the change is made, or the reason it was not. `None` when the server did
/// not answer: the old page then stays as it is.
type Answer = Option<Result<(), Option<String>>>;

struct Write(Change, Value);
impl Request for Write {
    type Output = Answer;
    fn writes(&self) -> bool {
        true
    }
    fn run(self, client: &Client, session: &Session) -> navigation::Result<Answer> {
        let action = match self.0 {
            Change::Task => "edit_task",
            Change::Session => "stop_session",
            Change::Follow => "edit_user",
        };
        let request = HttpRequest::post(format!("{}/api/actions/{action}", session.link.endpoint))
            .header("X-API-Key", &session.link.key)
            .header("Content-Type", "application/json")
            .timeout(Duration::from_secs(5))
            .body(self.1.to_string().into_bytes());
        Ok(crate::transport::send(client, &request)
            .ok()
            .and_then(|reply| {
                let reason = reply.reason().to_owned();
                let bytes = reply.read_to_end_limited(8 * 1024 * 1024).ok()?;
                crate::load::read(&reason, &bytes)
            })
            .map(|answer| answer.map(drop)))
    }
}

/// A change on its way.
pub(super) struct Sent {
    change: Change,
    pending: Option<Pending<Answer>>,
}

impl State {
    fn change_task(&mut self, change: Change, body: Value) {
        if !self.navigation.same_session(&self.status) {
            return self.suspend_screens();
        }
        let Some(open) = &mut self.navigation.work.open else {
            return;
        };
        let pending = self
            .status
            .as_ref()
            .ok()
            .zip(self.commands.as_ref())
            .and_then(|(session, commands)| {
                navigation::dispatch(commands, session, Write(change, body))
            });
        match pending {
            Some(pending) => open.writes.push(Sent {
                change,
                pending: Some(pending),
            }),
            None => open.problem = Some(navigation::UNSENT.into()),
        }
    }

    /// Takes the answers that have arrived, as `edit`, `stopRunningSession` and `follow` do.
    pub(super) fn poll_task_writes(&mut self) -> bool {
        let Some(open) = &mut self.navigation.work.open else {
            return false;
        };
        let (mut changed, mut view, mut sessions, mut me) = (false, false, false, false);
        open.writes.retain_mut(|sent| {
            let Some(answer) = Pending::poll(&mut sent.pending, navigation::UNSENT) else {
                return true;
            };
            changed = true;
            let answer = match answer {
                Ok(Some(answer)) => answer,
                Ok(None) => return false,
                Err(unsent) => {
                    open.problem = Some(unsent.into());
                    return false;
                }
            };
            let made = answer.is_ok();
            let fallback = if sent.change == Change::Session {
                "Could not stop the session."
            } else {
                "That did not work."
            };
            open.problem = answer
                .err()
                .map(|why| why.unwrap_or_else(|| fallback.into()));
            match sent.change {
                Change::Task => view = true,
                Change::Session => sessions |= made,
                Change::Follow => me = true,
            }
            false
        });
        if view {
            open.view.reload();
        }
        if sessions && let Some(picked) = &mut open.picked {
            picked.sessions.reload();
        }
        if me && let Some(me) = &mut open.me {
            me.reload();
        }
        changed
    }
}

/// A button that sends `body`.
fn act(kind: Kind, key: &str, label: &str, change: Change, body: Value) -> El {
    controls::btn(kind, Size::Small, key, label)
        .on_press(move |s: &mut State| s.change_task(change, body.clone()))
}

/// The body of `edit_task` for this task.
fn patch(id: &str, fields: impl IntoIterator<Item = (&'static str, Value)>) -> Value {
    let all = std::iter::once(("id", id.into())).chain(fields);
    Value::Object(all.map(|(field, value)| (field.into(), value)).collect())
}

/// A question, review or document. `on` is the part it hangs on, when not the picked one.
struct Thing<'a> {
    key: &'a str,
    icon: El,
    title: &'a str,
    why: String,
    on: Option<&'a str>,
    waits: bool,
    open: Box<dyn Fn(&mut State, &mut Tx)>,
}

/// The picked part, and what the box says about it.
pub(super) struct Part<'a, 'b> {
    pub(super) open: &'a Open,
    pub(super) tree: &'b task_page::Tree<'a>,
    pub(super) task: &'a Value,
    pub(super) people: &'b task_page::People<'a>,
    pub(super) running: &'b HashSet<&'a str>,
    pub(super) runs: &'b [task_page::Run<'a>],
    pub(super) owner: &'b dyn Fn(&Value) -> String,
    pub(super) now: i64,
}

impl<'a> Part<'a, '_> {
    fn id(&self) -> &'a str {
        string(self.task, "id").unwrap_or_default()
    }

    /// A person's first name.
    fn name(&self, id: &str) -> &str {
        self.people
            .get(id)
            .map_or("Someone", |p| short_name(p.name, false))
    }

    fn me(&self) -> Option<&'a Value> {
        self.open.me.as_ref()?.data()
    }

    fn picked(&self) -> Option<&'a super::Picked> {
        self.open.picked.as_ref().filter(|p| p.id == self.id())
    }

    /// Every part from this one down.
    fn below(&self) -> HashSet<&'a str> {
        let mut below = HashSet::new();
        let mut next = vec![self.task];
        while let Some(task) = next.pop() {
            below.extend(string(task, "id"));
            next.extend(self.tree.children(task));
        }
        below
    }

    pub(super) fn view(&self, state_words: &str) -> El {
        let title = string(self.task, "title").unwrap_or_default();
        let mut side = vec![
            page::tbox_head(title, state_words),
            page::tbox_acts(self.buttons()).key("task-acts"),
        ];
        side.extend(
            self.open
                .problem
                .as_deref()
                .filter(|why| !why.is_empty())
                .map(|why| page::none(why).key("task-problem")),
        );
        side.push(self.facts().key("task-facts"));
        side.extend(self.attached());
        side.extend(self.runs());
        page::tbox("About this task", side)
    }

    fn buttons(&self) -> Vec<El> {
        let task = self.task;
        let id = self.id();
        let done = self.tree.finished(task);
        let stopped = paused(task) == Some(Paused::Stopped);
        let held = paused(task) == Some(Paused::Hold);
        let state = task_state(task);
        let accept_on_start = matches!(state, Some(TaskState::Proposed | TaskState::Hold));
        let run_owner = string(task, "ownerAgentId")
            .and_then(|owner| self.people.get(owner))
            .is_some_and(|p| p.run && p.status != Some("retired"));
        let can_start = paused(task).is_none()
            && (accept_on_start
                || matches!(state, Some(TaskState::Accepted | TaskState::InProgress)))
            && !run_owner;
        let you = self
            .me()
            .and_then(|me| string(me.get("user")?, "id"))
            .unwrap_or_default();

        let mut buttons = Vec::new();
        if let Some(me) = self.me() {
            let follow = rows(me.get("follows")).iter().find(|f| {
                string(f, "objectId") == Some(id) && string(f, "event") == Some("task.changed")
            });
            let change = match follow {
                Some(f) => object([(
                    "remove",
                    Value::Array(vec![string(f, "id").unwrap_or_default().into()]),
                )]),
                None => object([(
                    "add",
                    Value::Array(vec![object([
                        ("event", "task.changed".into()),
                        ("objectId", id.into()),
                    ])]),
                )]),
            };
            let label = if follow.is_some() {
                "Following"
            } else {
                "Follow"
            };
            let body = object([("id", you.into()), ("follows", change)]);
            buttons.push(
                act(Kind::Plain, "task-follow", label, Change::Follow, body)
                    .checked(follow.is_some()),
            );
        }
        if state == Some(TaskState::Done) && string(task, "parentTaskId").is_none() {
            let archived = string(task, "archivedAt").is_some();
            let label = if archived { "Unarchive" } else { "Archive" };
            let body = patch(id, [("archived", (!archived).into())]);
            buttons.push(
                act(Kind::Plain, "task-archive", label, Change::Task, body).checked(archived),
            );
        }
        if !done && stopped {
            let body = patch(id, [("paused", Value::Null)]);
            buttons.push(act(
                Kind::Accent,
                "task-again",
                "Start again",
                Change::Task,
                body,
            ));
        }
        if can_start {
            let accept = accept_on_start.then(|| ("state", "accepted".into()));
            let body = patch(id, std::iter::once(("startRun", true.into())).chain(accept));
            buttons.push(act(Kind::Accent, "task-start", "Start", Change::Task, body));
        }
        if !(done || stopped) {
            let (label, to) = if held {
                ("Take off hold", Value::Null)
            } else {
                ("Put on hold", "hold".into())
            };
            let body = patch(id, [("paused", to)]);
            buttons.push(act(Kind::Plain, "task-hold", label, Change::Task, body));
        }
        let running = self.picked().and_then(|p| {
            rows(p.sessions.data())
                .iter()
                .find(|s| string(s, "taskId") == Some(id) && string(s, "state") == Some("running"))
        });
        if let Some(session) = running {
            let body = object([("id", string(session, "id").unwrap_or_default().into())]);
            buttons.push(act(
                Kind::Plain,
                "task-stop-session",
                "Stop session",
                Change::Session,
                body,
            ));
        }
        if !(done || stopped) {
            let body = patch(id, [("paused", "stopped".into())]);
            buttons.push(act(
                Kind::Plain,
                "task-stop",
                "Stop task",
                Change::Task,
                body,
            ));
        }
        let lines = rows(task.get("doneWhen"));
        let reviewed = lines.iter().any(|l| string(l, "by") == Some("review"));
        if !(done || reviewed || stopped) {
            let id = id.to_owned();
            let lines = lines.to_vec();
            let how = format!("{} asked for this review", self.name(you));
            buttons.push(
                controls::btn(Kind::Plain, Size::Small, "task-review", "Ask for a review")
                    .on_press(move |s: &mut State| {
                        let Ok(line) = crate::draft::new_key() else {
                            return;
                        };
                        let mut lines = lines.clone();
                        lines.push(object([
                            ("id", line.into()),
                            (
                                "what",
                                "A person looked at it before it counts as done.".into(),
                            ),
                            ("by", "review".into()),
                            ("state", "open".into()),
                            ("how", how.as_str().into()),
                        ]));
                        let body = patch(&id, [("doneWhen", Value::Array(lines))]);
                        s.change_task(Change::Task, body);
                    }),
            );
        }
        buttons
    }

    fn facts(&self) -> El {
        let task = self.task;
        let ago = |at: &str| task_page::ago(at, self.now);
        let done = self.tree.finished(task);
        let when = if done {
            format!("Finished {}", ago(task_page::finished_at(task)))
        } else if !matches!(
            task_state(task),
            Some(TaskState::Proposed | TaskState::Accepted)
        ) {
            format!(
                "Started {}",
                ago(string(task, "createdAt").unwrap_or_default())
            )
        } else if self.running.contains(self.id()) {
            "Starting".into()
        } else {
            "Not started".into()
        };
        let owns = format!("{} owns this", (self.owner)(task));
        let mut facts = vec![page::fact(&owns), page::fact(&when)];
        let thread = self.picked().and_then(|p| p.thread.data()?.get("thread"));
        if let Some(thread) = thread.filter(|t| task_page::came_from(task, t)) {
            let route = Route::conversation(string(thread, "id").unwrap_or_default());
            let title = string(thread, "computedTitle").unwrap_or_default();
            let link = page::tbox_link("task-came-from", &format!("Thread · {title}")).on_press(
                move |s: &mut State, tx: &mut Tx| {
                    s.go(route.clone(), tx);
                },
            );
            facts.push(page::fact_with("Came from", link));
        }
        if done {
            facts.push(page::fact(task_page::closing(task)));
        }
        page::tbox_facts(facts)
    }

    fn asks(&self, below: &HashSet<&str>, kind: &str) -> Vec<Thing<'a>> {
        self.open
            .around
            .asks
            .iter()
            .filter(|(task, m)| below.contains(task.as_str()) && string(m, "type") == Some(kind))
            .map(|(task, message)| {
                let of = |field| string(message, field).unwrap_or_default();
                let question = kind == "questionnaire";
                let (need, verb) = if question {
                    (marks::Need::Input, "Asked")
                } else {
                    (marks::Need::Review, "Raised")
                };
                let at = task_page::ago(of("createdAt"), self.now);
                // The question is answered on this page; a review opens in its conversation.
                let route = Route::review(of("threadId"), of("id"));
                let root = string(self.tree.root, "id").unwrap_or_default().to_owned();
                let (task_id, id) = (task.clone(), of("id").to_owned());
                Thing {
                    key: of("id"),
                    icon: marks::need(need, marks::NeedBox::Attached),
                    title: message
                        .get("payload")
                        .and_then(|p| string(p, "title"))
                        .unwrap_or_default(),
                    why: format!("{verb} by {} {at}", self.name(of("senderId"))),
                    on: (task != self.id()).then_some(task.as_str()),
                    waits: true,
                    open: Box::new(move |s: &mut State, tx: &mut Tx| {
                        if question {
                            s.ask_on_page(&root, &task_id, &id, tx);
                        } else {
                            s.go(route.clone(), tx);
                        }
                    }),
                }
            })
            .collect()
    }

    fn document(&self, row: &'a Value) -> Thing<'a> {
        let of = |field| string(row, field).unwrap_or_default();
        let app = of("format") == "html";
        let by = format!(
            "{} {} · {}",
            if of("status") == "proposed" {
                "Draft by"
            } else {
                "By"
            },
            self.name(of("updatedBy")),
            task_page::ago(of("updatedAt"), self.now)
        );
        let why = match app
            .then(|| app_page::summary(of("body")))
            .flatten()
            .filter(|s| !s.is_empty())
        {
            Some(summary) => format!("App · {summary} · {by}"),
            None if app => format!("App · {by}"),
            None => by,
        };
        let id = of("id").to_owned();
        let kind = if app {
            icons::Thing::App
        } else {
            icons::Thing::Document
        };
        Thing {
            key: of("id"),
            icon: page::att_icon(kind),
            title: of("title"),
            why,
            on: string(row, "parentId").filter(|&parent| parent != self.id()),
            waits: false,
            open: Box::new(move |s: &mut State, tx: &mut Tx| {
                if app {
                    s.open_app(AppRef::Document(id.clone()), tx);
                } else {
                    s.go(Route::document(id.clone()), tx);
                }
            }),
        }
    }

    fn row(&self, thing: Thing, quiet: bool) -> El {
        let root = string(self.tree.root, "id").unwrap_or_default();
        let on = thing.on.map(|part| {
            let name = self
                .tree
                .get(part)
                .and_then(|t| string(t, "title"))
                .unwrap_or_default();
            (name, super::pick(root, part))
        });
        page::att(
            thing.key,
            thing.icon,
            thing.title,
            &thing.why,
            on,
            quiet,
            thing.open,
        )
    }

    /// The questions, the reviews and the documents, each under its own line.
    fn attached(&self) -> Vec<El> {
        let below = self.below();
        let id = self.id();
        let mut documents: Vec<&Value> = self.open.around.documents.iter().collect();
        documents.sort_by(|a, b| string(b, "updatedAt").cmp(&string(a, "updatedAt")));
        let own: Vec<_> = documents
            .iter()
            .filter(|d| string(d, "parentId") == Some(id))
            .map(|d| self.document(d))
            .collect();
        let made_below: Vec<_> = documents
            .iter()
            .filter(|d| string(d, "parentId").is_some_and(|p| p != id && below.contains(p)))
            .map(|d| self.document(d))
            .collect();
        let more = self.picked().is_some_and(|p| p.more);
        [
            ("Questions", self.asks(&below, "questionnaire"), Vec::new()),
            ("Reviews", self.asks(&below, "review"), Vec::new()),
            ("Documents", own, made_below),
        ]
        .into_iter()
        .filter(|(_, items, rest)| !items.is_empty() || !rest.is_empty())
        .map(|(title, items, rest)| {
            let waiting = items.iter().filter(|x| x.waits).count();
            let open = if waiting > 0 {
                format!("{waiting} open")
            } else {
                String::new()
            };
            let mut section = vec![page::tbox_title(title, &open)];
            section.extend(items.into_iter().map(|x| self.row(x, false)));
            if !rest.is_empty() {
                let verb = if more { "Hide" } else { "Show" };
                let label = format!(
                    "{verb} {} more, made while working on its parts",
                    rest.len()
                );
                section.push(controls::link("task-more", &label).expanded(more).on_press(
                    |s: &mut State| {
                        let open = s.navigation.work.open.as_mut();
                        if let Some(picked) = open.and_then(|o| o.picked.as_mut()) {
                            picked.more = !picked.more;
                        }
                    },
                ));
                if more {
                    section.extend(rest.into_iter().map(|x| self.row(x, true)));
                }
            }
            page::tbox_sec(section).key(format!("task-{title}"))
        })
        .collect()
    }

    fn runs(&self) -> Option<El> {
        if self.runs.is_empty() {
            return None;
        }
        let said = |words: Option<&'a str>| words.filter(|w| !w.is_empty());
        let mut section = vec![page::tbox_title("Runs", "")];
        section.extend(self.runs.iter().map(|run| {
            let came = if run.state != "ended" {
                page::Run::Notes(if run.state == "running" {
                    "Running"
                } else {
                    "Queued"
                })
            } else if let Some(failure) = said(run.failure) {
                page::Run::Failure(failure)
            } else if let Some(notes) = said(run.notes) {
                page::Run::Notes(notes)
            } else {
                page::Run::Empty("Ended")
            };
            let when = said(run.when).map(|at| task_page::ago(at, self.now));
            page::tbox_session(run.name, came, when.as_deref()).key(format!("run-{}", run.id))
        }));
        Some(
            page::tbox_sec(section)
                .role("region")
                .label("Runs")
                .key("task-runs"),
        )
    }
}
