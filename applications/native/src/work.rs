mod around;
mod graph;
#[cfg(test)]
mod page_tests;
#[cfg(test)]
mod parts_tests;
mod task_box;
#[cfg(test)]
mod task_box_tests;
mod task_page;
use crate::design::{
    self, content,
    graph::{Arrow, Branch},
    marks, page, surfaces, theme,
};
use crate::load::{Load, NO_REASON};
use crate::route::{AppRef, Page, Route};
use crate::{
    State,
    app::Session,
    navigation::Destination,
    reader::{object, string},
    sidebar_data::{need, paused, task_state},
};
use graph::Slot;
use hyperidle_domain::transitions::TaskState;
use rune::{El, Tx, col};
use rune_json::Value;
use std::collections::HashSet;
use task_page::{People, Tree};

/// The open task page. Each read is one of the old page's, and reloads on the same topics.
struct Open {
    /// The task of the address. A part's own address is replaced by its top task's.
    id: String,
    part: Option<String>,
    view: Load,
    users: Option<Load>,
    running: Option<Load>,
    workflow: Option<(String, Load)>,
    /// Who you are and what you follow.
    me: Option<Load>,
    picked: Option<Picked>,
    around: around::Around,
    /// Parents whose long row of finished parts was opened up.
    unfolded: HashSet<String>,
    tried: bool,
    /// What the last change that was not made said.
    problem: Option<String>,
    /// Changes under way. They are made even after the page is left.
    writes: Vec<task_box::Sent>,
}

/// What is read about the picked part.
struct Picked {
    id: String,
    sessions: Load,
    thread: Load,
    /// The documents made on its parts are unfolded.
    more: bool,
}

impl Open {
    /// `open_task`'s answer, once it is for a whole task.
    fn data(&self) -> Option<&Value> {
        self.view.data().filter(|d| top_of(d).is_none())
    }

    fn tree(&self) -> Option<Tree<'_>> {
        let data = self.data()?;
        Some(Tree::new(data.get("task")?, rows(data.get("children"))))
    }

    /// The part in the address if the task has it, else the task.
    fn selected(&self) -> Option<&Value> {
        Some(self.tree()?.selected(self.part.as_deref()))
    }

    fn loads(&mut self) -> impl Iterator<Item = &mut Load> {
        let picked = self.picked.iter_mut();
        std::iter::once(&mut self.view)
            .chain(self.users.iter_mut())
            .chain(self.running.iter_mut())
            .chain(self.workflow.iter_mut().map(|w| &mut w.1))
            .chain(self.me.iter_mut())
            .chain(picked.flat_map(|p| [&mut p.sessions, &mut p.thread]))
            .chain(self.around.loads())
    }
}

fn rows(value: Option<&Value>) -> &[Value] {
    value.and_then(Value::as_array).unwrap_or_default()
}

/// The top task of one that is a part, as `open_task` names its ancestors.
fn top_of(data: &Value) -> Option<&str> {
    string(rows(data.get("ancestors")).first()?, "id")
}

#[derive(Default)]
pub struct Panel {
    open: Option<Open>,
}

impl Panel {
    /// The picked part, once the task is read.
    pub(crate) fn task_id(&self) -> Option<String> {
        let task = self.open.as_ref()?.selected()?;
        string(task, "id").map(str::to_owned)
    }

    pub(crate) fn reread(&mut self) {
        for load in self.open.iter_mut().flat_map(Open::loads) {
            load.reload();
        }
    }

    pub(crate) fn topics(&self) -> Vec<String> {
        let Some(open) = &self.open else {
            return Vec::new();
        };
        let mut topics = vec![
            format!("task:{}", open.id),
            "users".into(),
            "sessions:running".into(),
        ];
        // Once the task is loaded, follow only the part that actually resolved in the tree.
        let part = if open.data().is_some() {
            self.task_id().filter(|p| p != &open.id)
        } else {
            open.part.as_ref().filter(|p| **p != open.id).cloned()
        };
        topics.extend(part.map(|p| format!("task:{p}")));
        let thread = open.selected().and_then(|t| string(t, "threadId"));
        topics.extend(thread.map(|t| format!("thread:{t}")));
        topics
    }

    pub(crate) fn changed(&mut self, topic: &str) {
        let Some(open) = &mut self.open else {
            return;
        };
        // The people read also follows the picked part when it differs from the root.
        let picked_part = open
            .selected()
            .and_then(|t| string(t, "id"))
            .filter(|id| *id != open.id)
            .map(str::to_owned);
        if let (Some(sel), Some(users)) = (picked_part.as_deref(), &mut open.users)
            && topic.strip_prefix("task:") == Some(sel)
        {
            users.reload();
        }
        for load in open.loads() {
            load.changed(topic);
        }
    }
}

fn load(
    state: &State,
    session: &Session,
    action: &'static str,
    input: Value,
    topics: &[&str],
) -> Load {
    let wake = state.wake.clone();
    let wake = wake.unwrap_or_else(|| std::sync::Arc::new(|| {}));
    Load::new(&session.link, action, input.to_string(), topics, wake)
}

fn ids(list: &[&str]) -> Value {
    Value::Array(list.iter().map(|&id| id.into()).collect())
}

impl State {
    /// Opens `/work/<id>?part=<part>`. The same task keeps what was read.
    pub(crate) fn open_work_task(&mut self, id: String, part: Option<String>, tx: &mut Tx) {
        if let Some(open) = &mut self.navigation.work.open
            && open.id == id
        {
            if open.part != part {
                open.part = part;
                tx.clear_text_selection();
                self.read_picked();
            }
            return;
        }
        let Ok(session) = self.status.clone() else {
            return;
        };
        let task = format!("task:{id}");
        let input = object([("id", id.as_str().into())]);
        let open = Open {
            view: load(self, &session, "open_task", input, &[&task]),
            users: None,
            running: None,
            workflow: None,
            me: None,
            picked: None,
            around: Default::default(),
            unfolded: Default::default(),
            tried: false,
            problem: None,
            writes: Vec::new(),
            id,
            part,
        };
        self.navigation.work.open = Some(open);
        tx.clear_text_selection();
    }

    /// Starts the reads that hang on what `open_task` said (once per whole task / picked part).
    fn read_picked(&mut self) {
        let Ok(session) = self.status.clone() else {
            return;
        };
        let Some(open) = &self.navigation.work.open else {
            return;
        };
        let Some(tree) = open.tree() else {
            return;
        };
        let root_topic = format!("task:{}", open.id);
        let users = open.users.is_none().then(|| {
            load(
                self,
                &session,
                "search_users",
                object([("runs", true.into())]),
                &["users", &root_topic],
            )
        });
        let running = open.running.is_none().then(|| {
            load(
                self,
                &session,
                "search_sessions",
                object([("state", "running".into())]),
                &["sessions:running"],
            )
        });
        let wf_id = string(tree.root, "workflowId").map(str::to_owned);
        let workflow = wf_id
            .as_deref()
            .filter(|id| open.workflow.as_ref().is_none_or(|(had, _)| had != id))
            .map(|id| {
                let input = object([("ids", ids(&[id]))]);
                let read = load(self, &session, "search_workflows", input, &[]);
                (id.to_owned(), read)
            });
        let me = open
            .me
            .is_none()
            .then(|| load(self, &session, "open_user", object([]), &[]));
        let selected = tree.selected(open.part.as_deref());
        let picked = string(selected, "id")
            .filter(|id| open.picked.as_ref().is_none_or(|p| p.id != *id))
            .map(|id| {
                let topic = format!("task:{id}");
                let thread = string(selected, "threadId").unwrap_or_default();
                Picked {
                    id: id.into(),
                    sessions: load(
                        self,
                        &session,
                        "search_sessions",
                        object([("taskId", id.into())]),
                        &[&topic],
                    ),
                    thread: load(
                        self,
                        &session,
                        "open_thread",
                        object([("id", thread.into())]),
                        &[&format!("thread:{thread}")],
                    ),
                    more: false,
                }
            });
        let p = &mut self.navigation.work;
        if let Some(open) = &mut p.open {
            if let Some(users) = users {
                open.users = Some(users);
            }
            if let Some(running) = running {
                open.running = Some(running);
            }
            if wf_id.is_none() {
                open.workflow = None;
            } else if let Some(workflow) = workflow {
                open.workflow = Some(workflow);
            }
            if let Some(me) = me {
                open.me = Some(me);
            }
            if let Some(picked) = picked {
                open.picked = Some(picked);
            }
        }
    }

    /// Reads again what is around the task, after `open_task` answered for it.
    fn read_around(&mut self) {
        let Ok(session) = self.status.clone() else {
            return;
        };
        let Some(mut around) = self
            .navigation
            .work
            .open
            .as_mut()
            .map(|o| std::mem::take(&mut o.around))
        else {
            return;
        };
        let open = self.navigation.work.open.as_ref();
        if let Some(tree) = open.and_then(Open::tree) {
            around.read(&tree, |action, input| {
                load(self, &session, action, input, &[])
            });
        }
        if let Some(open) = &mut self.navigation.work.open {
            open.around = around;
        }
    }

    /// A part's own address leads to its task.
    fn lead_to_top(&mut self, tx: &mut Tx) {
        let Some(open) = &self.navigation.work.open else {
            return;
        };
        let Some(top) = open.view.data().and_then(top_of).map(str::to_owned) else {
            return;
        };
        let part = open.id.clone();
        if top == part {
            return;
        }
        let history = &mut self.navigation.places.history;
        if matches!(&history.current().page, Page::Task { id, .. } if *id == part) {
            history.replace(
                Page::Task {
                    id: top.clone(),
                    part: Some(part.clone()),
                }
                .into(),
            );
            self.follow_address();
        }
        self.open_work_task(top, Some(part), tx);
    }

    pub fn poll_work(&mut self, tx: &mut Tx) -> bool {
        if self.navigation.destination != Destination::Work {
            return false;
        }
        if !self.navigation.same_session(&self.status) {
            self.suspend_screens();
            tx.clear_text_selection();
            return true;
        }
        let (mut changed, mut answered) = (false, false);
        if let (Ok(session), Some(open)) = (&self.status, &mut self.navigation.work.open) {
            open.view.reconnect(&session.link);
            if open.view.poll() {
                (changed, answered) = (true, true);
            }
            for load in open.loads().skip(1) {
                load.reconnect(&session.link);
                changed |= load.poll();
            }
        }
        if answered
            && let Some(open) = &mut self.navigation.work.open
            && open.view.problem().is_some()
        {
            // The old page goes, with what it had read.
            open.around = Default::default();
            open.problem = None;
        }
        if answered
            && self
                .navigation
                .work
                .open
                .as_ref()
                .is_some_and(|o| o.view.problem().is_none())
        {
            if let Some(open) = &mut self.navigation.work.open {
                open.tried = false;
            }
            self.lead_to_top(tx);
            self.read_around();
        }
        if let Some(open) = &mut self.navigation.work.open {
            open.around.finish();
        }
        if changed {
            self.read_picked();
        }
        changed | self.poll_task_writes()
    }
}

fn people(open: &Open) -> People<'_> {
    crate::reader::people_of(rows(open.users.as_ref().and_then(Load::data)))
}

/// Where one task or part of the page stands, with its mark.
fn stand<'a>(tree: &Tree<'a>, task: &'a Value, said: &str) -> El {
    let need = need(task).filter(|_| {
        paused(task).is_none() && !tree.finished(task) && tree.children(task).is_empty()
    });
    page::stand(
        need.map(|n| marks::need(graph::icon_of(n), marks::NeedBox::Plain)),
        said,
    )
}

/// What the task is after, in words, or as an app that opens beside it.
fn description(task: &Value) -> Vec<El> {
    let Some(words) = string(task, "description").filter(|d| !d.is_empty()) else {
        return Vec::new();
    };
    let t = theme();
    let id = string(task, "id").unwrap_or_default().to_owned();
    if string(task, "descriptionFormat") == Some("html") {
        return vec![
            content::app_card(format!("task-app-{id}"), words, true)
                .self_stretch() // app.css .tk-main
                .max_w(t.measure(t.t_lead)) // app.css .made in .tk-main (font: --t-lead)
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    s.open_app(AppRef::Task(id.clone()), tx);
                }),
        ];
    }
    content::rich_text(
        &format!("task-about-{id}"),
        words,
        &[],
        t.t_lead, // app.css .tk-main
        t.ink,
        crate::reader::follow,
    )
    .into_iter()
    .map(|block| block.max_w(page::MEASURE))
    .collect()
}

/// Written by the owner: the outcome once it is done, its notes while it runs or waits.
fn summary(task: &Value, owner: &str, now_ms: i64) -> [El; 2] {
    let state = task_state(task);
    let done = state == Some(TaskState::Done);
    let written = string(task, if done { "outcomeSummary" } else { "notes" });
    let lines: Vec<&str> = written
        .unwrap_or_default()
        .split('\n')
        .filter(|l| !l.chars().all(content::js_space))
        .collect();
    if lines.is_empty() {
        let started = !matches!(
            state,
            Some(TaskState::Proposed | TaskState::Accepted | TaskState::Hold)
        );
        let none = if started {
            "No summary yet."
        } else {
            "No summary yet. It has not started."
        };
        return [page::section_head("Summary", ""), page::section_none(none)];
    }
    let when = if done {
        format!(
            "written when it finished, {}",
            task_page::ago(task_page::finished_at(task), now_ms)
        )
    } else {
        let updated = string(task, "updatedAt").unwrap_or_default();
        format!("updated {}", task_page::ago(updated, now_ms))
    };
    [
        page::section_head("Summary", &format!("by {owner} · {when}")),
        page::task_list(&lines),
    ]
}

/// Goes to the whole task or one of its parts.
fn pick(root: &str, id: &str) -> impl Fn(&mut State, &mut Tx) + 'static {
    let route = Route::from(Page::Task {
        id: root.into(),
        part: (id != root).then(|| id.into()),
    });
    move |s: &mut State, tx: &mut Tx| {
        s.go(route.clone(), tx);
    }
}

fn title_of(task: &Value) -> &str {
    string(task, "title").unwrap_or_default()
}

/// One chip for each slot, with the chips of its parts.
fn branches<'a>(
    slots: &[Slot<'a>],
    tree: &Tree<'a>,
    focus: &graph::Focus<'a>,
    said: &graph::Said<'a, '_>,
    index: &graph::Index<'a, '_>,
) -> Vec<Branch> {
    let root = string(tree.root, "id").unwrap_or_default();
    slots
        .iter()
        .map(|slot| match slot {
            Slot::Part(task, below) => {
                let id = string(task, "id").unwrap_or_default();
                let chip = index.chip(tree, task, focus, said);
                let away = index.away(tree, task);
                let away: Vec<&str> = away.iter().map(String::as_str).collect();
                let mark = match &chip.mark {
                    graph::Mark::Need(kind) => marks::NodeMark::Need(*kind),
                    graph::Mark::Running(who) => marks::NodeMark::Running(who),
                    graph::Mark::Done => marks::NodeMark::Done,
                    graph::Mark::Stopped => marks::NodeMark::Stopped,
                    graph::Mark::Half => marks::NodeMark::Half,
                    graph::Mark::Open => marks::NodeMark::Open,
                };
                let node = marks::Node {
                    mark,
                    title: title_of(task),
                    words: &chip.words,
                    head: chip.head,
                    done: chip.done,
                    path: chip.path,
                    more: false,
                    pressed: Some(focus.picked(task)),
                    inside: &chip.inside,
                    away: &away,
                    hidden: chip.hidden,
                };
                Branch {
                    key: format!("part-{id}"),
                    chip: marks::node(format!("work-part-{id}"), node).on_press(pick(root, id)),
                    kids: branches(below, tree, focus, said, index),
                }
            }
            Slot::Folded { parent, count } => {
                let title = format!("{count} earlier, done");
                let node = marks::Node {
                    mark: marks::NodeMark::Done,
                    title: &title,
                    words: "Show them",
                    more: true,
                    ..Default::default()
                };
                let parent = (*parent).to_owned();
                let chip = marks::node(format!("work-more-{parent}"), node).on_press(
                    move |s: &mut State, _: &mut Tx| {
                        if let Some(open) = &mut s.navigation.work.open {
                            open.unfolded.insert(parent.clone());
                        }
                    },
                );
                Branch {
                    key: "earlier".to_owned(),
                    chip,
                    kids: vec![],
                }
            }
        })
        .collect()
}

/// The parts of the task as a graph, around the picked one.
fn parts<'a>(tree: &Tree<'a>, sel: &'a Value, open: &Open, said: &graph::Said<'a, '_>) -> El {
    let focus = graph::Focus::new(tree, sel);
    let slots = graph::slots(tree, focus.from, &focus, &open.unfolded);
    let drawn = graph::drawn(&slots);
    let index = graph::Index::new(tree, &drawn, said);
    let arrows = index
        .arrows(tree, &drawn)
        .into_iter()
        .map(|(from, to, way, open)| Arrow {
            from: format!("work-part-{from}"),
            to: format!("work-part-{to}"),
            way,
            open,
        })
        .collect();
    let chips = branches(&slots, tree, &focus, said, &index);
    design::graph::graph(focus.columns > 2, chips, arrows)
}

pub fn view(state: &State, base: El) -> El {
    let Some(open) = &state.navigation.work.open else {
        return base;
    };
    let chip = marks::chip(marks::Chip::Quiet, "Task").self_center();
    if let Some(why) = open.view.problem() {
        let why = if why.is_empty() { NO_REASON } else { why };
        let failed = surfaces::failed(
            "failed",
            "This task",
            why,
            open.tried,
            |s: &mut State, _| {
                if let Some(open) = &mut s.navigation.work.open {
                    open.tried = true;
                    open.view.reload();
                }
            },
        );
        return base.child(page::detail(Some(page::detail_head([chip])), [failed]));
    }
    let Some(tree) = open.tree() else {
        return base;
    };
    let root = tree.root;
    let sel = tree.selected(open.part.as_deref());
    let root_id = string(root, "id").unwrap_or_default();
    let sel_id = string(sel, "id").unwrap_or_default();
    let picked = open.picked.as_ref().filter(|p| p.id == sel_id);
    let people = people(open);
    let runs = task_page::runs_of(
        rows(picked.and_then(|p| p.sessions.data()))
            .iter()
            .filter(|s| string(s, "taskId") == Some(sel_id)),
        &people,
    );
    let owner = |t: &Value| {
        let runs = if string(t, "id") == Some(sel_id) {
            &runs[..]
        } else {
            &[]
        };
        task_page::owner_name(t, &people, runs)
    };
    let running = task_page::running_task_ids(
        &tree,
        rows(open.running.as_ref().and_then(Load::data)),
        |id| {
            people
                .get(id)
                .is_some_and(|p| p.run && p.status != Some("retired"))
        },
    );
    let now = state.clock().now_ms;
    let stands = |t| {
        let said = task_page::stand_line(&tree, t, &running, &owner, now);
        stand(&tree, t, &said)
    };
    let head_words = |t| task_page::head_words(&tree, t, &running, &owner);

    let mut main = vec![page::page_title(title_of(root)), stands(root)];
    let workflow = open.workflow.as_ref().and_then(|(id, read)| {
        let row = rows(read.data()).first()?;
        (string(root, "workflowId") == Some(id)).then_some((id, row))
    });
    if let Some((id, workflow)) = workflow {
        let steps = rows(workflow.get("steps"));
        let step = steps
            .iter()
            .position(|s| string(s, "id") == string(root, "workflowStepId"));
        let lead = step.map_or_else(
            || "A removed step of ".into(),
            |n| format!("Step {} of {} of ", n + 1, steps.len()),
        );
        let route = Route::from(Page::Workflow { id: id.clone() });
        let name = string(workflow, "name").unwrap_or_default();
        let link =
            page::wf_link("task-workflow", name).on_press(move |s: &mut State, tx: &mut Tx| {
                s.go(route.clone(), tx);
            });
        main.push(page::wf_made(&lead, link).key("task-workflow-row"));
    }
    main.extend(description(root));
    let mut column = page::column(main);

    if !tree.children(root).is_empty() {
        let tally = task_page::tally(&tree, root, &running);
        let mut map = col().key("tk-map").w_full().gap(theme().sp_3);
        map = map.child(page::section_head("Parts", &tally));
        if sel_id != root_id {
            let mut back =
                vec![page::crumb("crumb-task", "The whole task").on_press(pick(root_id, root_id))];
            back.extend(tree.path_to(sel_id).into_iter().map(|id| {
                let name = tree.get(id).map_or("", title_of);
                page::crumb(format!("crumb-{id}"), name).on_press(pick(root_id, id))
            }));
            map = map.child(page::crumbs(
                "Where you are in this task",
                back,
                title_of(sel),
            ));
        }
        let said = graph::Said {
            running: &running,
            owner: &owner,
            documents: &open.around.documents,
            asks: &open.around.asks,
        };
        column = column.child(
            map.child(parts(&tree, sel, open, &said))
                .role("region")
                .label("Parts of this task"),
        );
    }

    let mut part = Vec::new();
    if sel_id != root_id {
        part.push(page::part_title(title_of(sel)));
        part.push(stands(sel));
        part.extend(description(sel));
    }
    let reasons: Vec<_> = rows(sel.get("reasons"))
        .iter()
        .map(content::to_reason)
        .collect();
    if !reasons.is_empty() {
        part.push(content::reasons(content::Place::Task, &reasons));
    }
    let closes: Vec<_> = rows(sel.get("doneWhen"))
        .iter()
        .map(content::to_close)
        .collect();
    if !closes.is_empty() {
        part.push(content::closes(content::Place::Task, "Done when", &closes));
    }
    part.extend(summary(sel, &owner(sel), now));
    let thread = Route::conversation(string(sel, "threadId").unwrap_or_default());
    part.push(page::section_head_with(
        "Conversation",
        page::tbox_link("task-conversation", "also in Conversations").on_press(
            move |s: &mut State, tx: &mut Tx| {
                s.go(thread.clone(), tx);
            },
        ),
    ));
    column = column.child(page::part(sel_id, sel_id != root_id, part));

    let box_of = task_box::Part {
        open,
        tree: &tree,
        task: sel,
        people: &people,
        running: &running,
        runs: &runs,
        owner: &owner,
        now,
    };
    let side = box_of.view(&head_words(sel));

    let head = page::detail_head([chip, page::doc_state(&head_words(root))]);
    base.child(page::detail(Some(head), [page::page(column, side)]))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::{
        app::{Command, Session},
        local::Connection,
        navigation::refresh_tests::Live,
    };
    use rune::Runtime;
    use std::{
        io::{Read, Write},
        path::PathBuf,
        sync::mpsc,
        time::{Duration, Instant},
    };

    pub(crate) fn state() -> (State, mpsc::Receiver<Command>) {
        let (commands, jobs) = mpsc::channel();
        (
            State {
                look: Default::default(),
                lost: false,
                navigation: Default::default(),
                profile: PathBuf::new(),
                status: Ok(Session {
                    link: Connection {
                        workspace: "w".into(),
                        boot: "b".into(),
                        endpoint: crate::local::Endpoint::Local(1),
                        key: "secret".into(),
                    },
                    user: "u".into(),
                }),
                notice: None,
                pending: false,
                name: Default::default(),
                company: Default::default(),
                commands: Some(commands),
                reader: Default::default(),
                find: Default::default(),
                conversation: Default::default(),
                you: Default::default(),
                composer: Default::default(),
                deliveries: Vec::new(),
                updates: None,
                live: None,
                sidebar: None,
                wake: None,
                huddle: Default::default(),
                pane: None,
                moment: None,
            },
            jobs,
        )
    }

    /// Polls until `done`; the page's reads run on their own threads.
    pub(crate) fn until(live: &mut Live, done: impl Fn(&Live) -> bool) {
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            live.work();
            live.poll();
            if done(live) {
                break;
            }
            assert!(Instant::now() < end, "never happened: {:?}", live.shown());
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    pub(crate) fn read_http(stream: &mut std::net::TcpStream) -> String {
        let mut bytes = Vec::new();
        loop {
            let mut buf = [0; 8192];
            let n = stream.read(&mut buf).unwrap();
            assert!(n > 0);
            bytes.extend_from_slice(&buf[..n]);
            if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                let headers = String::from_utf8_lossy(&bytes[..end]);
                let length = headers
                    .lines()
                    .find_map(|l| {
                        let (k, v) = l.split_once(':')?;
                        k.eq_ignore_ascii_case("content-length")
                            .then(|| v.trim().parse::<usize>().unwrap())
                    })
                    .unwrap_or(0);
                if bytes.len() >= end + 4 + length {
                    break;
                }
            }
        }
        String::from_utf8(bytes).unwrap()
    }

    pub(crate) fn write_http(stream: &mut std::net::TcpStream, status: &str, body: &str) {
        write!(
            stream,
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
    }

    pub(crate) fn focused_key(rt: &Runtime<State>) -> Option<String> {
        rt.elements()
            .into_iter()
            .find(|el| el.focused && !el.exiting)
            .and_then(|el| el.key)
    }
}
