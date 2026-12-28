//! Find's Ask: a question to one agent or program in a new conversation.

pub mod new;

use crate::design::controls::{Css, button, input};
use crate::{
    State,
    app::{Command, Status},
    draft::Record,
    local::Connection,
    reader::{object, post, string},
};
use rune::{El, ScrollSpec, TextEdit, Tx, col, row, text};
use rune_http::Client;
use rune_json::Value;
use std::{
    collections::HashSet,
    sync::mpsc::{self, Receiver, Sender, TryRecvError},
};

#[derive(Clone, Debug, PartialEq)]
pub struct Member {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) program: Option<&'static str>,
}

impl Member {
    #[cfg(test)]
    pub(crate) fn test_member(id: &str, name: &str) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            program: None,
        }
    }

    pub(crate) fn program(program: &'static str) -> Self {
        Self {
            id: format!("program:{program}"),
            name: format!("@{program}"),
            program: Some(program),
        }
    }

    pub(crate) fn label(&self) -> String {
        format!(
            "{} ({})",
            self.name,
            if self.program.is_some() {
                "Program"
            } else {
                "Agent"
            }
        )
    }
}

const PROGRAMS: [&str; 2] = ["claude", "codex"];

pub enum Request {
    SearchAsk(String),
    CreateAsk(Option<String>, String, crate::transport::WriteKey),
}

#[derive(Debug, PartialEq)]
pub enum Output {
    Members(Vec<Member>),
    Created(String),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Failure {
    Unavailable,
    Unknown,
}

pub type Reply = Sender<Result<Output, Failure>>;

impl Request {
    pub fn run(self, client: &Client, link: &Connection, user: &str) -> Result<Output, Failure> {
        match self {
            Self::SearchAsk(query) => search_ask(client, link, user, &query).map(Output::Members),
            Self::CreateAsk(agent, title, key) => key
                .write(|| create_ask(client, link, agent.as_deref(), &title))
                .map(Output::Created),
        }
    }
}

fn search_ask(
    client: &Client,
    link: &Connection,
    user: &str,
    query: &str,
) -> Result<Vec<Member>, Failure> {
    let data = post(client, link, "/api/actions/search_users", object([]))
        .map_err(|_| Failure::Unavailable)?;
    let rows = data.as_array().ok_or(Failure::Unavailable)?;
    let needle = query.trim().to_lowercase();
    let mut shadowed = HashSet::new();
    for row in rows {
        if string(row, "role") == Some("system") {
            continue;
        }
        if let Some(id) = string(row, "id").filter(|id| !id.trim().is_empty()) {
            shadowed.insert(id.to_lowercase());
        }
        if row.get("run").and_then(Value::as_bool) != Some(true)
            && let Some(raw_name) = string(row, "name")
        {
            let lower = raw_name.trim().to_lowercase();
            if !lower.is_empty() {
                shadowed.insert(lower);
            }
        }
    }
    let mut agents: Vec<(bool, String, Member)> = Vec::new();
    for row in rows {
        let Some(id) = string(row, "id").filter(|id| !id.trim().is_empty()) else {
            continue;
        };
        let Some(raw_name) = string(row, "name") else {
            continue;
        };
        let trimmed = raw_name.trim();
        if trimmed.is_empty()
            || string(row, "kind") != Some("ai")
            || id == user
            || string(row, "status") == Some("retired")
            || string(row, "role") == Some("system")
            || row.get("run").and_then(Value::as_bool) == Some(true)
            || agents.iter().any(|(_, _, existing)| existing.id == id)
        {
            continue;
        }
        if !needle.is_empty() && !trimmed.to_lowercase().contains(&needle) {
            continue;
        }
        let owned = string(row, "ownerUserId") == Some(user);
        let created = string(row, "createdAt").unwrap_or("").to_owned();
        agents.push((
            !owned,
            created,
            Member {
                id: id.into(),
                name: trimmed.into(),
                program: None,
            },
        ));
    }
    agents.sort_by(|a, b| (a.0, &a.1, &a.2.name, &a.2.id).cmp(&(b.0, &b.1, &b.2.name, &b.2.id)));
    let mut members: Vec<Member> = agents.into_iter().map(|(_, _, member)| member).collect();
    for program in PROGRAMS {
        if shadowed.contains(program) {
            continue;
        }
        let at = format!("@{program}");
        if needle.is_empty()
            || program.contains(&needle)
            || at.contains(&needle)
            || "program".contains(&needle)
        {
            members.push(Member::program(program));
        }
    }
    Ok(members)
}

pub fn create_ask(
    client: &Client,
    link: &Connection,
    agent: Option<&str>,
    title: &str,
) -> Result<String, Failure> {
    let title = title.trim();
    if title.encode_utf16().count() > 512 {
        return Err(Failure::Unavailable);
    }
    let mut fields = Vec::new();
    if let Some(id) = agent {
        if id.trim().is_empty() {
            return Err(Failure::Unavailable);
        }
        fields.push(("members".into(), Value::Array(vec![id.into()])));
    }
    if !title.is_empty() {
        fields.push(("title".into(), title.into()));
    }
    match new::adjust_thread(client, link, &Value::Object(fields).to_string()) {
        new::Adjusted::Done(id) => Ok(id),
        new::Adjusted::Refused(_) => Err(Failure::Unavailable),
        new::Adjusted::Unknown(_) => Err(Failure::Unknown),
    }
}

#[derive(Default)]
pub struct Panel {
    key: crate::transport::WriteKey,
    pub open: bool,
    owner: Option<(String, String)>,
    search: TextEdit,
    title: TextEdit,
    pub(crate) question: TextEdit,
    results: Vec<Member>,
    selected: Option<Member>,
    searching: Option<String>,
    queued_search: bool,
    pending: Option<Receiver<Result<Output, Failure>>>,
    pub(crate) creating: bool,
    unknown: bool,
    notice: Option<&'static str>,
}

impl Panel {
    pub fn preediting(&self) -> bool {
        self.title.preedit().is_some()
            || self.search.preedit().is_some()
            || self.question.preedit().is_some()
    }

    pub(crate) fn ask_message(&self) -> Option<String> {
        let target = self.selected.as_ref()?;
        let body = self.question.text.trim();
        if body.is_empty() {
            return None;
        }
        Some(match target.program {
            Some(program) => format!("@{program}\n\n{body}"),
            None => body.to_owned(),
        })
    }

    fn ask_title(&self) -> String {
        let explicit = self.title.text.trim();
        if !explicit.is_empty() {
            return explicit.to_owned();
        }
        let cleaned = self.question.text.trim().replace(['\r', '\n'], " ");
        let mut units = 0usize;
        let mut end = 0usize;
        for (idx, ch) in cleaned.char_indices() {
            let next = units + ch.len_utf16();
            if next > 120 {
                break;
            }
            units = next;
            end = idx + ch.len_utf8();
        }
        cleaned[..end].trim().to_owned()
    }

    fn question_too_long(&self) -> bool {
        let prefix = self
            .selected
            .as_ref()
            .and_then(|member| member.program)
            .map_or(0, |program| program.len() + 3);
        self.question.text.trim().encode_utf16().count() + prefix > 16_384
    }

    fn same_session(&self, status: &Status) -> bool {
        match (status, &self.owner) {
            (Ok(session), Some((workspace, user))) if !session.user.is_empty() => {
                workspace == &session.link.workspace && user == &session.user
            }
            _ => false,
        }
    }

    fn ready(&self) -> bool {
        if self.pending.is_some()
            || self.creating
            || self.unknown
            || self.title.preedit().is_some()
            || self.title.text.trim().encode_utf16().count() > 512
        {
            return false;
        }
        !self.question.is_composing()
            && self.selected.is_some()
            && self
                .ask_message()
                .is_some_and(|message| crate::composer::valid_text(&message))
    }
}

impl State {
    fn request_conversation(&mut self, request: Request) {
        let (Ok(session), Some(commands)) = (&self.status, &self.commands) else {
            self.conversation.notice = Some("Workspace unavailable. Try again.");
            return;
        };
        if !self.conversation.same_session(&self.status) {
            self.conversation = Panel::default();
            return;
        }
        let creating = matches!(request, Request::CreateAsk(..));
        let searching = match &request {
            Request::SearchAsk(query) => Some(query.clone()),
            Request::CreateAsk(..) => None,
        };
        let (reply, response) = mpsc::channel();
        if commands
            .send(Command::Conversation(session.clone(), request, reply))
            .is_ok()
        {
            self.conversation.pending = Some(response);
            self.conversation.creating = creating;
            self.conversation.searching = searching;
            self.conversation.queued_search = false;
            self.conversation.notice = None;
        } else {
            self.conversation.notice = Some("Workspace unavailable. Try again.");
        }
    }

    fn search_members(&mut self) {
        let panel = &mut self.conversation;
        if !panel.open || panel.creating || panel.unknown || panel.search.preedit().is_some() {
            return;
        }
        panel.results.clear();
        panel.notice = None;
        if panel.pending.is_some() {
            panel.queued_search = true;
            return;
        }
        let query = panel.search.text.trim().into();
        self.request_conversation(Request::SearchAsk(query));
    }

    fn add_member(&mut self, member: Member, tx: &mut Tx) {
        if self.conversation.creating || self.conversation.unknown {
            return;
        }
        self.conversation.selected = Some(member);
        if self.conversation.ready() {
            tx.focus("create-conversation", false);
        } else if self.conversation.question.text.trim().is_empty() {
            tx.focus("ask-question", false);
        } else {
            tx.focus("conversation-search", false);
        }
    }

    fn remove_member(&mut self, id: &str, tx: &mut Tx) {
        if self.conversation.creating || self.conversation.unknown {
            return;
        }
        if self
            .conversation
            .selected
            .as_ref()
            .is_some_and(|member| member.id == id)
        {
            self.conversation.selected = None;
        }
        if self
            .conversation
            .results
            .iter()
            .any(|member| member.id == id)
        {
            let key = format!("add-member-{id}");
            tx.focus(key.clone(), false);
            tx.scroll_into_view(key);
        } else {
            tx.focus("conversation-search", false);
        }
    }

    fn create_conversation(&mut self) {
        let panel = &self.conversation;
        if !panel.ready() {
            return;
        }
        let selected = panel.selected.as_ref().unwrap();
        let target = selected.program.is_none().then(|| selected.id.clone());
        self.request_conversation(Request::CreateAsk(
            target,
            panel.ask_title(),
            panel.key.clone(),
        ));
    }

    pub(crate) fn open_panel(&mut self, question: TextEdit, tx: &mut Tx) {
        if self.conversation.creating {
            return;
        }
        let Ok(session) = &self.status else {
            return;
        };
        if session.user.is_empty() {
            return;
        }
        let owner = (session.link.workspace.clone(), session.user.clone());
        self.save_edit();
        tx.clear_text_selection();
        self.conversation = Panel {
            open: true,
            owner: Some(owner),
            question,
            ..Panel::default()
        };
        tx.focus("ask-question", false);
        self.search_members();
    }

    /// Back from Ask to Find, with what was typed.
    pub fn cancel_conversation(&mut self, tx: &mut Tx) {
        if self.conversation.open && !self.conversation.creating {
            let panel = std::mem::take(&mut self.conversation);
            let question = panel.question.text.clone();
            self.reader.refresh_now();
            self.find.resume(&question, tx);
        }
    }

    pub fn suspend_conversation(&mut self) {
        self.find.ask = None;
        self.conversation = Panel::default();
    }

    pub fn poll_conversation(&mut self, tx: &mut Tx) -> bool {
        if self.conversation.open && !self.conversation.same_session(&self.status) {
            self.conversation = Panel::default();
            return true;
        }
        let panel = &mut self.conversation;
        let Some(reply) = &panel.pending else {
            return false;
        };
        let result = match reply.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) if panel.creating => Err(Failure::Unknown),
            Err(TryRecvError::Disconnected) => Err(Failure::Unavailable),
        };
        panel.pending = None;
        let creating = std::mem::take(&mut panel.creating);
        let searching = panel.searching.take();
        if !creating {
            if std::mem::take(&mut panel.queued_search) {
                self.search_members();
                return true;
            }
            if searching.as_deref() != Some(panel.search.text.trim()) {
                return true;
            }
        }
        match result {
            Ok(Output::Members(members)) => {
                panel.results = members;
                if panel.results.is_empty() {
                    panel.notice = Some("No matching agents or programs.");
                }
            }
            Ok(Output::Created(id)) => {
                let ask_text = self.conversation.ask_message();
                self.adopt_history();
                if !self.navigation.is_home() {
                    self.leave_screens();
                }
                self.conversation = Panel::default();
                self.find = Default::default();
                let route = crate::route::Route::conversation(&id);
                let history = &mut self.navigation.places.history;
                if matches!(
                    history.current().page,
                    crate::route::Page::NewConversation { .. }
                ) {
                    history.replace(route);
                } else {
                    history.push(route);
                }
                tx.clear_text_selection();
                tx.focus_when_shown("message-draft", false);
                let pending_ask = if let (Some(text), Ok(session)) = (ask_text, &self.status) {
                    let scope = session.scope(&id);
                    match scope.exists(&self.profile) {
                        Ok(false) => {
                            let _ = scope.save(
                                &self.profile,
                                &Record {
                                    text: text.clone(),
                                    key: None,
                                },
                            );
                            Some((scope, text))
                        }
                        Ok(true) | Err(_) => None,
                    }
                } else {
                    None
                };
                self.read_conversation(id);
                self.find.ask = pending_ask;
            }
            Err(Failure::Unknown) => {
                panel.unknown = true;
                panel.notice =
                    Some("Could not confirm creation. Try again. It won’t be created twice.");
                tx.focus("retry-conversation", false);
            }
            Err(Failure::Unavailable) => {
                panel.notice = Some(if creating {
                    "Workspace unavailable. Try again."
                } else {
                    "Agent search unavailable. Try again."
                });
                if creating {
                    let target = if panel.ready() {
                        "create-conversation"
                    } else {
                        "conversation-search"
                    };
                    tx.focus(target, false);
                }
            }
        }
        true
    }
}

pub fn view(state: &State, base: El) -> El {
    let panel = &state.conversation;
    let mut base = base.child(text("Ask an agent or program").color(crate::design::theme().ink));
    if panel.creating {
        return base.child(text("Starting question…").color(crate::design::theme().ink_2));
    }
    base = base.child(button("cancel-conversation", "Cancel").on_press(State::cancel_conversation));
    if let Some(notice) = panel.notice {
        base = base.child(
            text(notice)
                .key("conversation-notice")
                .color(crate::design::theme().ink_2)
                .wrap(),
        );
    }
    if panel.unknown {
        base = base.child(
            button("retry-conversation", "Try again").on_press(|s: &mut State| {
                if std::mem::take(&mut s.conversation.unknown) {
                    s.create_conversation();
                }
            }),
        );
        if !panel.question.text.trim().is_empty() {
            base = base.child(
                text(panel.question.text.clone())
                    .color(crate::design::theme().ink)
                    .wrap()
                    .select_text(),
            );
        }
        return base;
    }
    base = base.child(
        input(&panel.question, "ask-question", "Question")
            .on_edit_opt(|s: &mut State| {
                (!s.conversation.creating && !s.conversation.unknown)
                    .then_some(&mut s.conversation.question)
            })
            .on_submit(|s: &mut State, tx: &mut Tx| {
                if s.conversation.ready() {
                    s.create_conversation();
                } else {
                    tx.focus("conversation-search", false);
                }
            }),
    );
    if panel.question_too_long() {
        base = base.child(
            text("Question is too long.")
                .key("ask-question-too-long")
                .color(crate::design::theme().ink_2)
                .wrap(),
        );
    }
    base = base
        .child(
            input(&panel.title, "conversation-title", "Title (optional)")
                .on_edit_opt(|s: &mut State| {
                    (!s.conversation.creating && !s.conversation.unknown)
                        .then_some(&mut s.conversation.title)
                })
                .on_submit(|_: &mut State, tx: &mut Tx| tx.focus("conversation-search", false)),
        )
        .child(
            row()
                .gap(8.)
                .child(
                    input(
                        &panel.search,
                        "conversation-search",
                        "Search agents and programs",
                    )
                    .on_edit_opt(|s: &mut State| {
                        (!s.conversation.creating && !s.conversation.unknown)
                            .then_some(&mut s.conversation.search)
                    })
                    .on_input_change(|s: &mut State, _| {
                        s.conversation.results.clear();
                        s.conversation.notice = None;
                    })
                    .on_submit(|s: &mut State, _| s.search_members()),
                )
                .child(
                    button("search-members", "Search").on_press(|s: &mut State| s.search_members()),
                ),
        );
    if panel.title.text.trim().encode_utf16().count() > 512 {
        base = base.child(
            text("Use 512 characters or fewer for the title.")
                .key("conversation-title-too-long")
                .color(crate::design::theme().ink_2)
                .wrap(),
        );
    }
    let mut list = col().gap(6.).w_full();
    if let Some(member) = &panel.selected {
        let id = member.id.clone();
        list = list.child(
            button(
                format!("remove-member-{id}"),
                &format!("Remove {}", member.label()),
            )
            .on_press(move |s: &mut State, tx: &mut Tx| s.remove_member(&id, tx)),
        );
    }
    if panel.pending.is_some() {
        list = list.child(text("Searching…").color(crate::design::theme().ink_2));
    }
    for member in &panel.results {
        if panel
            .selected
            .as_ref()
            .is_some_and(|selected| selected.id == member.id)
        {
            continue;
        }
        let member = member.clone();
        list = list.child(
            button(format!("add-member-{}", member.id), &member.label())
                .on_press(move |s: &mut State, tx: &mut Tx| s.add_member(member.clone(), tx)),
        );
    }
    let ready = panel.ready();
    base = base.child(
        button("create-conversation", "Ask")
            .focusable(ready)
            .off(!ready)
            .on_press(|s: &mut State| s.create_conversation()),
    );
    base.child(
        col()
            .grow(1.)
            .shrink()
            .w_full()
            .scroll(ScrollSpec::default())
            .child(list),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{app::Session, draft::new_key, local::Connection};
    use rune::{Env, Runtime};
    use std::fs;

    fn session(workspace: &str, user: &str, boot: &str) -> Session {
        Session {
            link: Connection {
                workspace: workspace.into(),
                boot: boot.into(),
                endpoint: crate::local::Endpoint::Local(1),
                key: "k".into(),
            },
            user: user.into(),
        }
    }

    fn state_with(profile: std::path::PathBuf, status: Status, commands: Sender<Command>) -> State {
        State {
            look: Default::default(),
            lost: false,
            navigation: Default::default(),
            profile,
            status,
            notice: None,
            pending: false,
            name: TextEdit::default(),
            company: TextEdit::default(),
            commands: Some(commands),
            reader: Default::default(),
            find: Default::default(),
            conversation: Default::default(),
            composer: Default::default(),
            deliveries: Vec::new(),
            updates: None,
            live: None,
            sidebar: None,
            wake: None,
            huddle: Default::default(),
            pane: None,
            moment: None,
        }
    }

    fn member(id: &str, name: &str) -> Member {
        Member {
            id: id.into(),
            name: name.into(),
            program: None,
        }
    }

    #[test]
    fn ask_requires_question_and_one_agent_and_blocks_duplicate_creation() {
        let mut panel = Panel {
            question: TextEdit::default(),
            ..Default::default()
        };
        panel.selected = Some(member("agent", "Agent"));
        assert!(!panel.ready());
        panel.question = TextEdit::new("What changed?");
        assert!(panel.ready());
        panel.creating = true;
        assert!(!panel.ready());
        panel.creating = false;
        panel.unknown = true;
        assert!(!panel.ready());
    }

    #[test]
    fn suspend_wipes_conversation_panel() {
        let profile = std::env::temp_dir().join(new_key().unwrap());
        fs::create_dir(&profile).unwrap();
        let s1 = session("ws-1", "u-1", "b-1");
        let (commands, requests) = mpsc::channel();
        let state = state_with(profile.clone(), Ok(s1), commands);
        let mut rt = Runtime::new(state, crate::view, (720., 580.), Env::new(false, 2.));
        rt.update(|s, tx| s.open_panel(TextEdit::default(), tx));
        let Command::Conversation(_, Request::SearchAsk(_), reply) = requests.try_recv().unwrap()
        else {
            panic!("expected search");
        };
        reply
            .send(Ok(Output::Members(vec![member("p1", "Pat")])))
            .unwrap();
        rt.update(|s, tx| assert!(s.poll_conversation(tx)));
        rt.update(|s, tx| s.add_member(member("p1", "Pat"), tx));
        rt.state.conversation.title = TextEdit::new("Draft title");

        rt.state.suspend_conversation();
        assert!(!rt.state.conversation.open);
        assert!(rt.state.conversation.selected.is_none());
        assert!(rt.state.conversation.title.text.is_empty());

        fs::remove_dir_all(profile).unwrap();
    }
}
