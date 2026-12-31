//! The Ask side of the box (Find.tsx `ask`, `askable`, `Answer`; find-hits.ts `answering`): a
//! question becomes a thread with an agent, and the answer is read from that thread.

use crate::design::content;
use crate::design::controls;
use crate::design::{compose, palette, theme};
use crate::transport::Client;
use crate::{
    State,
    app::Session,
    draft::new_key,
    load::Load,
    navigation::{self, Pending, UNSENT},
    reader::{ask, object, string},
    route::Route,
    transport::WriteKey,
};
use hyperidle_domain::js_space;
use rune::{El, ScrollSpec, Tx, col, row, text};
use serde_json::Value;
use std::collections::HashSet;

pub(super) const HINT: &str = "Ask anything — an agent answers with sources";
const NOT_STARTED: &str = "The question did not start.";
const NOT_SENT: &str = "It did not send.";

/// Who can be asked: an agent, or a program that starts a run.
#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub(super) id: String,
    pub(super) name: String,
    program: Option<&'static str>,
}

#[cfg(test)]
impl Target {
    pub(crate) fn id(&self) -> &str {
        &self.id
    }

    pub(crate) fn name(&self) -> &str {
        &self.name
    }
}

/// Your oldest agents first, then everyone else's agents, then programs that start a run.
pub(crate) fn askable<'a>(users: impl Iterator<Item = &'a Value>, you: &str) -> Vec<Target> {
    let field = |user: &'a Value, key| string(user, key).unwrap_or_default();
    let users: Vec<&Value> = users
        .filter(|u| u.get("run").and_then(Value::as_bool) != Some(true))
        .filter(|u| field(u, "role") != "system")
        .collect();
    let mut agents: Vec<&Value> = users
        .iter()
        .copied()
        .filter(|u| field(u, "kind") == "ai" && field(u, "status") != "retired")
        .collect();
    agents.sort_by_key(|u| (field(u, "ownerUserId") != you, field(u, "createdAt")));
    let agents = agents.into_iter().map(|u| Target {
        id: field(u, "id").to_owned(),
        name: field(u, "name").to_owned(),
        program: None,
    });
    // A named agent or person with a program's name takes it over.
    let programs = ["claude", "codex"].into_iter().filter(|program| {
        !users
            .iter()
            .any(|u| field(u, "name").to_lowercase() == *program)
    });
    agents
        .chain(programs.map(|program| Target {
            id: format!("program:{program}"),
            name: format!("@{program}"),
            program: Some(program),
        }))
        .collect()
}

/// A question on its way. `create` and `message` are its keys: after a lost answer the same
/// question asked again under them cannot be saved or sent twice.
#[derive(Clone)]
struct Question {
    /// The thread it follows up in, none for the first.
    thread: Option<String>,
    agent: Target,
    words: String,
    create: WriteKey,
    message: String,
}

enum Asked {
    Sent(String, Target),
    Refused(String),
    Lost(Question),
}

impl navigation::Request for Question {
    type Output = Asked;
    fn writes(&self) -> bool {
        true
    }
    fn run(self, client: &Client, session: &Session) -> navigation::Result<Asked> {
        let call = |action: &str, body: &Value| {
            ask(client, &session.link, &format!("actions/{action}"), body)
        };
        let thread = match &self.thread {
            Some(thread) => thread.clone(),
            None => {
                // The first 120 UTF-16 units, as the old app cuts them.
                let mut units = 0;
                let title: String = self
                    .words
                    .chars()
                    .take_while(|c| {
                        units += c.len_utf16();
                        units <= 120
                    })
                    .collect();
                let mut fields = vec![("title".into(), title.into())];
                if self.agent.program.is_none() {
                    let members = vec![self.agent.id.as_str().into()];
                    fields.push(("members".into(), Value::Array(members)));
                }
                let body = Value::Object(fields.into_iter().collect());
                match self.create.write(|| call("adjust_thread", &body)) {
                    Ok(Ok(data)) => {
                        let id = data.get("thread").and_then(|t| string(t, "id"));
                        let Some(id) = id else {
                            return Ok(Asked::Lost(self));
                        };
                        id.to_owned()
                    }
                    Ok(Err(why)) => {
                        return Ok(Asked::Refused(why.unwrap_or_else(|| NOT_STARTED.into())));
                    }
                    Err(_) => return Ok(Asked::Lost(self)),
                }
            }
        };
        let words = match self.agent.program.filter(|_| self.thread.is_none()) {
            Some(program) => format!("@{program}\n\n{}", self.words),
            None => self.words.clone(),
        };
        let body = object([
            ("threadId", thread.as_str().into()),
            ("text", words.into()),
            ("clientKey", self.message.as_str().into()),
        ]);
        match call("send_message", &body) {
            Ok(Ok(_)) => {
                crate::transport::settled();
                Ok(Asked::Sent(thread, self.agent))
            }
            Ok(Err(why)) => {
                if self.thread.is_none() {
                    let body = object([("id", thread.into()), ("deleted", true.into())]);
                    let _ = call("adjust_thread", &body);
                }
                Ok(Asked::Refused(why.unwrap_or_else(|| NOT_SENT.into())))
            }
            Err(_) => Ok(Asked::Lost(self)),
        }
    }
}

/// What is read while an asked thread shows: the thread, and the titles of its sources.
struct Reads {
    thread: Load,
    answer: Answering,
    documents: Option<Load>,
    tasks: Option<Load>,
}

#[derive(Default)]
pub(super) struct Ask {
    pub(super) picked: Option<String>,
    /// The thread the question was saved as, and who it asked.
    pub(super) thread: Option<(String, Target)>,
    problem: Option<String>,
    pending: Option<Pending<Asked>>,
    lost: Option<Question>,
    reads: Option<Reads>,
}

impl Ask {
    /// Only a first question can be repeated from a fresh box. Signing out drops Find entirely.
    pub(super) fn closed(&mut self) -> Self {
        Self {
            lost: self.lost.take().filter(|q| q.thread.is_none()),
            ..Self::default()
        }
    }
}

#[derive(Default)]
struct Answering {
    /// What was said, oldest first: its id, whether you said it, and its words.
    said: Vec<(String, bool, String)>,
    /// Your question is the newest message: the answer is still to come.
    waiting: bool,
    /// What the others named in their answers, first mention first: whether a task, and its id.
    sources: Vec<(bool, String)>,
}

fn answering(thread: &Load, you: &str) -> Answering {
    let rows = thread
        .data()
        .and_then(|d| d.get("messages")?.as_array())
        .map(Vec::as_slice)
        .unwrap_or_default();
    let plain = rows.iter().rev().filter(|m| {
        string(m, "type") == Some("plain")
            && m.get("deletedAt").is_none_or(Value::is_null)
            && m.get("payload")
                .and_then(|p| p.get("redacted"))
                .and_then(Value::as_bool)
                != Some(true)
    });
    let mut said = Vec::new();
    let mut sources = Vec::new();
    let mut seen = HashSet::new();
    for m in plain {
        let payload = m.get("payload");
        let yours = string(m, "senderId") == Some(you);
        said.push((
            string(m, "id").unwrap_or_default().to_owned(),
            yours,
            payload
                .and_then(|p| string(p, "text"))
                .unwrap_or_default()
                .to_owned(),
        ));
        let refs = payload.and_then(|p| p.get("refs")?.as_array());
        for r in refs.into_iter().flatten().filter(|_| !yours) {
            let (kind, id) = (string(r, "kind"), string(r, "id"));
            if let (Some(kind @ ("document" | "task")), Some(id)) = (kind, id)
                && seen.insert(id)
            {
                sources.push((kind == "task", id.to_owned()));
            }
        }
    }
    let waiting = said.last().is_some_and(|&(_, yours, _)| yours);
    Answering {
        said,
        waiting,
        sources,
    }
}

impl State {
    /// Who answers: the thread's agent once asked, else the one picked, else the first.
    pub(super) fn asked_agent(&self) -> Option<Target> {
        self.chosen(&self.choices()).cloned()
    }

    fn chosen<'a>(&self, choices: &'a [Target]) -> Option<&'a Target> {
        let picked = choices
            .iter()
            .find(|a| Some(&a.id) == self.find.ask.picked.as_ref());
        picked.or(choices.first())
    }

    /// Who can be asked: only the thread's agent once there is a thread.
    fn choices(&self) -> Vec<Target> {
        if let Some((_, agent)) = &self.find.ask.thread {
            return vec![agent.clone()];
        }
        let Some(users) = self
            .find
            .users
            .as_ref()
            .and_then(Load::data)
            .and_then(Value::as_array)
        else {
            return Vec::new();
        };
        let Ok(session) = &self.status else {
            return Vec::new();
        };
        askable(users.iter(), &session.user)
    }

    /// Return in the field: saves the question as a thread, or follows up in it.
    pub(super) fn submit_question(&mut self) {
        let words = self.find.edit.text.trim_matches(js_space).to_owned();
        let Some(agent) = self.asked_agent() else {
            return;
        };
        if words.is_empty() || self.find.ask.pending.is_some() {
            return;
        }
        let thread = self.find.ask.thread.as_ref().map(|(id, _)| id.clone());
        let same = |q: &Question| q.thread == thread && q.agent.id == agent.id && q.words == words;
        let question = self
            .find
            .ask
            .lost
            .take()
            .filter(same)
            .unwrap_or_else(|| Question {
                thread,
                agent,
                words,
                create: WriteKey::default(),
                message: new_key().expect("system randomness"),
            });
        let (Ok(session), Some(commands)) = (&self.status, &self.commands) else {
            return;
        };
        self.find.ask.pending = navigation::dispatch(commands, session, question);
    }

    /// Starts reading the asked thread, when it is on screen.
    pub(super) fn read_answer(&mut self) {
        let (Ok(session), Some((thread, _))) = (&self.status, &self.find.ask.thread) else {
            return;
        };
        let wake = self
            .wake
            .clone()
            .unwrap_or_else(|| std::sync::Arc::new(|| {}));
        let input = object([("id", thread.as_str().into())]).to_string();
        let topic = format!("thread:{thread}");
        self.find.ask.reads = Some(Reads {
            answer: Answering::default(),
            thread: Load::new(&session.link, "open_thread", input, &[&topic], wake),
            documents: None,
            tasks: None,
        });
    }

    /// The box shows Find: what Ask read is read anew when it shows again.
    pub(super) fn close_answer(&mut self) {
        self.find.ask.reads = None;
    }

    pub(super) fn poll_ask(&mut self) -> bool {
        let mut changed = self.find.users.as_mut().is_some_and(|users| {
            if let Ok(session) = &self.status {
                users.reconnect(&session.link);
            }
            users.poll()
        });
        if let Some(result) = Pending::poll(&mut self.find.ask.pending, UNSENT) {
            changed = true;
            match result {
                Ok(Asked::Sent(id, agent)) => {
                    let first = self.find.ask.thread.is_none();
                    self.find.ask.thread = Some((id, agent));
                    self.find.ask.problem = None;
                    self.find.edit.clear();
                    if first && self.find.asking {
                        self.read_answer();
                    }
                }
                Ok(Asked::Refused(words)) => self.find.ask.problem = Some(words),
                Ok(Asked::Lost(question)) => self.find.ask.lost = Some(question),
                // The old page's call throws: nothing is said.
                Err(_) => {}
            }
        }
        let (Ok(session), Some(reads)) = (&self.status, &mut self.find.ask.reads) else {
            return changed;
        };
        let link = &session.link;
        reads.thread.reconnect(link);
        let arrived = reads.thread.poll();
        if arrived {
            let answer = answering(&reads.thread, &session.user);
            if answer.sources != reads.answer.sources {
                let titles = |task, action| {
                    let ids: Vec<Value> = answer
                        .sources
                        .iter()
                        .filter(|s| s.0 == task)
                        .map(|s| s.1.as_str().into())
                        .collect();
                    if ids.is_empty() {
                        return None;
                    }
                    let input = object([("ids", Value::Array(ids))]).to_string();
                    let wake = self
                        .wake
                        .clone()
                        .unwrap_or_else(|| std::sync::Arc::new(|| {}));
                    Some(Load::new(link, action, input, &[], wake))
                };
                reads.documents = titles(false, "search_documents");
                reads.tasks = titles(true, "search_tasks");
            }
            reads.answer = answer;
        }
        let titles = [&mut reads.documents, &mut reads.tasks]
            .into_iter()
            .flatten()
            .fold(false, |changed, load| {
                load.reconnect(link);
                load.poll() | changed
            });
        changed | arrived | titles
    }

    /// The topic of the thread on screen in the box.
    pub(crate) fn asked_topics(&self) -> Vec<String> {
        let reads = self.find.ask.reads.as_ref();
        reads.map_or_else(Vec::new, |r| r.thread.topics().to_vec())
    }

    pub(crate) fn asked_changed(&mut self, topic: &str) {
        if let Some(users) = &mut self.find.users {
            users.changed(topic);
        }
        if let Some(reads) = &mut self.find.ask.reads {
            reads.thread.changed(topic);
        }
    }

    /// The connection is back: the thread is read again.
    pub(crate) fn asked_reread(&mut self) {
        if let Some(users) = &mut self.find.users {
            users.reload();
        }
        if let Some(reads) = &mut self.find.ask.reads {
            reads.thread.reload();
        }
    }
}

/// app.css `.pal-ask`: who answers, then what was asked and answered.
pub(super) fn body(state: &State) -> El {
    let t = theme();
    let ask = &state.find.ask;
    let choices = state.choices();
    let agent = state.chosen(&choices);
    let mut said = col()
        .key("find-ask")
        .shrink()
        .min_h(0.)
        .px(t.sp_6)
        .py(t.sp_5)
        .gap(t.sp_4)
        .selection_group(true)
        .scroll(ScrollSpec::default())
        .child(asker(state, &choices, agent));
    match (&ask.thread, agent) {
        (Some(_), Some(agent)) => said = said.children(answer(state, agent)),
        (None, Some(agent)) => {
            said = said.child(none(format!(
                "↵ asks {}. The question is saved as a thread in Conversations, and the answer \
                 shows here as it is written.",
                agent.name
            )));
        }
        _ => {}
    }
    if let Some(why) = ask.problem.as_deref().filter(|why| !why.is_empty()) {
        said = said.child(compose::problem(why).key("ask-problem"));
    }
    said
}

/// app.css `.pal-ask .pal-none`
fn none(words: String) -> El {
    let t = theme();
    // The fallback font for ↵ shares the CSS line height.
    text(words)
        .font(t.t_meta)
        .line_height_mode(rune::LineHeightMode::TopAligned)
        .color(t.ink_3)
        .wrap()
}

/// app.css `.pal-asker`
fn asker(state: &State, agents: &[Target], agent: Option<&Target>) -> El {
    let t = theme();
    if agents.is_empty() {
        return none("No agent to ask.".into()).key("ask-nobody");
    }
    let options: Vec<(&str, &str)> = agents
        .iter()
        .map(|a| (a.id.as_str(), a.name.as_str()))
        .collect();
    let current = agent.map_or("", |a| a.id.as_str());
    let mut select = controls::select(
        "find-who",
        "Who answers",
        current,
        &options,
        |s: &mut State, id, _| s.find.ask.picked = Some(id.to_owned()),
    );
    if state.find.ask.thread.is_some() {
        // Chrome's own look of a `select:disabled`.
        select = select.disabled(true).focusable(false).opacity(0.7);
    }
    row()
        .items_center()
        .gap(t.sp_2)
        .child(text("Ask").font(t.t_meta).color(t.ink_3))
        .child(select.self_center())
}

/// `Answer`: what was said, who is still answering and the sources named.
fn answer(state: &State, agent: &Target) -> Vec<El> {
    let t = theme();
    let Some(reads) = &state.find.ask.reads else {
        return Vec::new();
    };
    let answering = &reads.answer;
    let measure = rune::text::measure("0", &[], t.t_lead, None).0 * 68.; // app.css .pal-ans
    let mut parts = Vec::new();
    for (id, yours, words) in &answering.said {
        parts.push(if *yours {
            text(content::collapse_space(words))
                .key(format!("ask-said-{id}"))
                .font(t.t_strong)
                .color(t.ink_2)
                .wrap()
        } else {
            let key = format!("ask-said-{id}");
            let follow = crate::reader::follow;
            let blocks = content::rich_text(&key, words, &[], t.t_lead, t.ink, follow);
            col().key(key).w_full().max_w(measure).children(blocks)
        });
    }
    if answering.waiting {
        parts.push(palette::answering(&agent.name));
    }
    if !answering.sources.is_empty() {
        let rows = answering.sources.iter().map(|(task, id)| {
            let id = id.as_str();
            let load = if *task {
                &reads.tasks
            } else {
                &reads.documents
            };
            let title = load
                .as_ref()
                .and_then(|l| l.data()?.as_array())
                .and_then(|rows| rows.iter().find(|r| string(r, "id") == Some(id)))
                .and_then(|r| string(r, "title"))
                .unwrap_or_default();
            let (kind, to) = if *task {
                ("Task", Route::task(id))
            } else {
                ("Document", Route::document(id))
            };
            palette::source(format!("ask-source-{id}"), kind, title)
                .on_press(move |s: &mut State, tx: &mut Tx| s.open_find_hit(to.clone(), tx))
        });
        parts.push(palette::sources(rows));
    }
    parts
}
