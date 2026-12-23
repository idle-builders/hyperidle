use crate::{
    State,
    app::{Command, IDENTITY_CHANGED, Status},
    field,
    local::Connection,
    reader::{Query, Window, button, object, post, string},
};
use rune::{Color, El, ScrollSpec, TextEdit, Tx, col, row, text};
use rune_http::Client;
use rune_json::Value;
use std::{
    collections::{HashMap, HashSet},
    sync::mpsc::{self, Receiver, Sender, TryRecvError},
};

pub(crate) const MENTION_SEARCH_LIMIT: usize = 50;
const MENTION_RESULT_LIMIT: usize = 8;

#[derive(Clone, Debug, PartialEq)]
pub struct Member {
    pub(crate) id: String,
    pub(crate) name: String,
    handle: String,
    agent: bool,
    program: bool,
}

impl Member {
    #[cfg(test)]
    pub(crate) fn test_member(id: &str, name: &str, agent: bool) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            handle: id.into(),
            agent,
            program: false,
        }
    }

    #[cfg(test)]
    pub(crate) fn test_agent(id: &str, name: &str, handle: &str) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            handle: handle.into(),
            agent: true,
            program: false,
        }
    }

    pub(crate) fn mention_handle(&self) -> &str {
        &self.handle
    }

    pub(crate) fn mention_label(&self) -> String {
        if self.program {
            format!("@{} (Program)", self.handle)
        } else if self.handle == self.name {
            format!("@{}", self.handle)
        } else {
            format!("{} (@{})", self.name, self.handle)
        }
    }

    pub(crate) fn label(&self) -> String {
        format!(
            "{} ({})",
            self.name,
            if self.agent { "Agent" } else { "Person" }
        )
    }
}

const PROGRAMS: [&str; 2] = ["claude", "codex"];

fn program_alias(query_lower: &str) -> Option<(&'static str, &str)> {
    for program in PROGRAMS {
        if let Some(rest) = query_lower.strip_prefix(&format!("{program}/")) {
            return Some((program, rest));
        }
    }
    None
}

fn valid_program_discipline(part: &str) -> bool {
    !part.is_empty()
        && part
            .chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '-')
}

fn safe_mention_name(raw: &str) -> bool {
    let trimmed = raw.trim();
    !trimmed.is_empty()
        && raw == trimmed
        && !raw.contains('@')
        && !raw.chars().any(char::is_control)
        && raw.encode_utf16().count() == raw.to_lowercase().encode_utf16().count()
}

pub enum Request {
    Search(String),
    SearchMentions(String),
    Create(Vec<String>, String),
}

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
        let mentions_only = matches!(&self, Self::SearchMentions(_));
        match self {
            Self::Search(name) | Self::SearchMentions(name) => {
                let name = name.trim();
                let query = name.to_lowercase();
                let program_query = mentions_only.then(|| program_alias(&query)).flatten();
                let search_name = program_query.map_or(name, |(program, _)| program);
                let body = if mentions_only {
                    if name.is_empty() {
                        return Ok(Output::Members(Vec::new()));
                    }
                    object([
                        ("name", search_name.into()),
                        ("limit", (MENTION_SEARCH_LIMIT as u64).into()),
                    ])
                } else if name.is_empty() {
                    object([])
                } else {
                    object([("name", name.into())])
                };
                let data = post(client, link, "/api/actions/search_users", body)
                    .map_err(|_| Failure::Unavailable)?;
                let rows = data.as_array().ok_or(Failure::Unavailable)?;
                let capped = mentions_only && rows.len() >= MENTION_SEARCH_LIMIT;
                let mut name_counts: HashMap<String, usize> = HashMap::new();
                let mut id_owners: HashMap<String, Option<&str>> = HashMap::new();
                if mentions_only {
                    let mut seen_ids = HashSet::new();
                    for row in rows {
                        if string(row, "role") == Some("system") {
                            continue;
                        }
                        if let Some(id) = string(row, "id").filter(|id| !id.trim().is_empty()) {
                            if !seen_ids.insert(id) {
                                continue;
                            }
                            id_owners
                                .entry(id.to_lowercase())
                                .and_modify(|owner| {
                                    if *owner != Some(id) {
                                        *owner = None;
                                    }
                                })
                                .or_insert(Some(id));
                        }
                        if row.get("run").and_then(Value::as_bool) != Some(true)
                            && let Some(raw_name) = string(row, "name")
                        {
                            let key = raw_name.trim().to_lowercase();
                            if !key.is_empty() {
                                *name_counts.entry(key).or_default() += 1;
                            }
                        }
                    }
                }
                let mut members: Vec<Member> = Vec::new();
                for row in rows {
                    let Some(id) = string(row, "id").filter(|id| !id.trim().is_empty()) else {
                        continue;
                    };
                    let Some(raw_name) = string(row, "name") else {
                        continue;
                    };
                    let trimmed = raw_name.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    let agent = match string(row, "kind") {
                        Some("human") => false,
                        Some("ai") => true,
                        _ => continue,
                    };
                    if id == user
                        || string(row, "status") == Some("retired")
                        || string(row, "role") == Some("system")
                        || row.get("run").and_then(Value::as_bool) == Some(true)
                        || members.iter().any(|existing| existing.id == id)
                    {
                        continue;
                    }
                    let handle = if mentions_only {
                        let lower = trimmed.to_lowercase();
                        let unique = !capped
                            && safe_mention_name(raw_name)
                            && name_counts.get(&lower).copied().unwrap_or(0) == 1
                            && !id_owners
                                .get(&lower)
                                .is_some_and(|owner| *owner != Some(id));
                        if unique { trimmed } else { id }
                    } else {
                        id
                    };
                    members.push(Member {
                        id: id.into(),
                        name: trimmed.into(),
                        handle: handle.into(),
                        agent,
                        program: false,
                    });
                }
                if mentions_only {
                    if let Some((program, _)) = program_query {
                        members.retain(|member| {
                            let lower = member.name.to_lowercase();
                            lower.contains(&query) || lower == program
                        });
                    }
                    for program in PROGRAMS {
                        let valid_alias = program_query.is_some_and(|(p, part)| {
                            p == program && valid_program_discipline(part)
                        });
                        if !capped
                            && (program.starts_with(&query) || valid_alias)
                            && !name_counts.contains_key(program)
                            && !id_owners.contains_key(program)
                            && !name_counts.contains_key(&query)
                            && !id_owners.contains_key(&query)
                        {
                            let handle = if valid_alias {
                                query.clone()
                            } else {
                                program.into()
                            };
                            members.push(Member {
                                id: format!("program:{handle}"),
                                name: handle.clone(),
                                handle,
                                agent: true,
                                program: true,
                            });
                        }
                    }
                    members.sort_by_key(|member| {
                        let lower = member.name.to_lowercase();
                        let rank = if lower == query {
                            0_u8
                        } else if lower.starts_with(&query) {
                            1_u8
                        } else {
                            2_u8
                        };
                        (rank, member.program)
                    });
                    members.truncate(MENTION_RESULT_LIMIT);
                }
                Ok(Output::Members(members))
            }
            Self::Create(members, title) => {
                create(client, link, members, &title).map(Output::Created)
            }
        }
    }
}

pub fn create(
    client: &Client,
    link: &Connection,
    members: Vec<String>,
    title: &str,
) -> Result<String, Failure> {
    let mut unique = Vec::new();
    for id in members {
        if id.trim().is_empty() {
            return Err(Failure::Unavailable);
        }
        if !unique.contains(&id) {
            unique.push(id);
        }
    }
    let title = title.trim();
    if unique.is_empty() || title.encode_utf16().count() > 512 {
        return Err(Failure::Unavailable);
    }
    let mut fields = vec![(
        "members".into(),
        Value::Array(unique.into_iter().map(Value::from).collect()),
    )];
    if !title.is_empty() {
        fields.push(("title".into(), title.into()));
    }
    let data = post(
        client,
        link,
        "/api/actions/adjust_thread",
        Value::Object(fields),
    )
    .map_err(|_| Failure::Unknown)?;
    data.get("thread")
        .and_then(|thread| string(thread, "id"))
        .filter(|id| !id.trim().is_empty())
        .map(str::to_owned)
        .ok_or(Failure::Unknown)
}

#[derive(Default)]
pub struct Panel {
    pub open: bool,
    owner: Option<(String, String)>,
    search: TextEdit,
    title: TextEdit,
    results: Vec<Member>,
    selected: Vec<Member>,
    searching: Option<String>,
    queued_search: bool,
    pending: Option<Receiver<Result<Output, Failure>>>,
    creating: bool,
    unknown: bool,
    notice: Option<&'static str>,
}

impl Panel {
    pub fn preediting(&self) -> bool {
        self.title.preedit().is_some() || self.search.preedit().is_some()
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
        self.pending.is_none()
            && !self.creating
            && !self.unknown
            && !self.selected.is_empty()
            && self.title.preedit().is_none()
            && self.title.text.trim().encode_utf16().count() <= 512
    }

    fn available(&self) -> Vec<&str> {
        self.results
            .iter()
            .filter(|member| !self.selected.iter().any(|picked| picked.id == member.id))
            .map(|member| member.id.as_str())
            .collect()
    }

    fn add(&mut self, member: Member) {
        if !self
            .selected
            .iter()
            .any(|selected| selected.id == member.id)
        {
            self.selected.push(member);
        }
    }
}

fn neighbor<'a>(ids: &'a [&'a str], removed: &str) -> Option<&'a str> {
    let pos = ids.iter().position(|&id| id == removed)?;
    ids.get(pos + 1)
        .or_else(|| pos.checked_sub(1).and_then(|i| ids.get(i)))
        .copied()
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
        let creating = matches!(request, Request::Create(..));
        let searching = match &request {
            Request::Search(query) => Some(query.clone()),
            Request::Create(..) | Request::SearchMentions(_) => None,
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
        self.request_conversation(Request::Search(query));
    }

    fn add_member(&mut self, member: Member, tx: &mut Tx) {
        if self.conversation.creating || self.conversation.unknown {
            return;
        }
        let next = neighbor(&self.conversation.available(), &member.id).map(str::to_owned);
        self.conversation.add(member);
        if let Some(id) = next {
            let key = format!("add-member-{id}");
            tx.focus(key.clone(), false);
            tx.scroll_into_view(key);
        } else if self.conversation.ready() {
            tx.focus("create-conversation", false);
        } else {
            tx.focus("conversation-search", false);
        }
    }

    fn remove_member(&mut self, id: &str, tx: &mut Tx) {
        if self.conversation.creating || self.conversation.unknown {
            return;
        }
        let selected: Vec<&str> = self
            .conversation
            .selected
            .iter()
            .map(|member| member.id.as_str())
            .collect();
        let next = neighbor(&selected, id).map(str::to_owned);
        self.conversation.selected.retain(|member| member.id != id);
        if let Some(next_id) = next {
            let key = format!("remove-member-{next_id}");
            tx.focus(key.clone(), false);
            tx.scroll_into_view(key);
        } else if self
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
        if panel.ready() {
            self.request_conversation(Request::Create(
                panel
                    .selected
                    .iter()
                    .map(|member| member.id.clone())
                    .collect(),
                panel.title.text.clone(),
            ));
        }
    }

    pub fn open_conversation(&mut self, tx: &mut Tx) {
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
            ..Panel::default()
        };
        tx.focus("conversation-search", false);
        self.search_members();
    }

    pub fn cancel_conversation(&mut self, tx: &mut Tx) {
        if !self.conversation.creating {
            self.conversation = Panel::default();
            self.reader.refresh_now();
            tx.focus("new-conversation", false);
        }
    }

    pub fn suspend_conversation(&mut self, next: &Status) {
        if !self.conversation.open {
            return;
        }
        let same = match next {
            Ok(_) => self.conversation.same_session(next),
            Err(message) => *message != IDENTITY_CHANGED,
        };
        if !same {
            self.conversation = Panel::default();
        } else if next.is_err() && !self.conversation.creating {
            self.conversation.pending = None;
            self.conversation.searching = None;
            self.conversation.results.clear();
            if !self.conversation.unknown {
                self.conversation.queued_search = true;
            }
        }
    }

    pub fn resume_conversation(&mut self) {
        if self.conversation.open
            && !self.conversation.creating
            && !self.conversation.unknown
            && self.conversation.pending.is_none()
            && self.conversation.queued_search
            && self.conversation.same_session(&self.status)
        {
            self.conversation.queued_search = false;
            self.search_members();
        }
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
                    panel.notice = Some("No matching people or agents.");
                }
            }
            Ok(Output::Created(id)) => {
                self.conversation = Panel::default();
                self.find.clear_return();
                tx.clear_text_selection();
                tx.focus_when_shown("message-draft", false);
                self.navigate(Query::Window(id, Window::Latest));
            }
            Err(Failure::Unknown) => {
                panel.unknown = true;
                panel.notice =
                    Some("Could not confirm creation. Check Recent for the conversation.");
                tx.focus("cancel-conversation", false);
            }
            Err(Failure::Unavailable) => {
                panel.notice = Some(if creating {
                    "Workspace unavailable. Try again."
                } else {
                    "Participant search unavailable. Try again."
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
    let mut base = base.child(text("New conversation").color(Color::srgb(0x282622)));
    if panel.creating {
        return base.child(text("Creating conversation…").color(Color::srgb(0x655e53)));
    }
    base = base.child(button("cancel-conversation", "Cancel").on_press(State::cancel_conversation));
    if let Some(notice) = panel.notice {
        base = base.child(text(notice).color(Color::srgb(0x655e53)).wrap());
    }
    if panel.unknown {
        return base;
    }
    base = base
        .child(
            field(&panel.title, "conversation-title", "Title (optional)")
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
                    field(
                        &panel.search,
                        "conversation-search",
                        "Search people and agents",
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
                .color(Color::srgb(0x655e53))
                .wrap(),
        );
    }
    let mut list = col().gap(6.).w_full();
    for member in &panel.selected {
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
        list = list.child(text("Searching…").color(Color::srgb(0x655e53)));
    }
    for member in &panel.results {
        if panel
            .selected
            .iter()
            .any(|selected| selected.id == member.id)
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
        button("create-conversation", "Create conversation")
            .focusable(ready)
            .disabled(!ready)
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
    use crate::{
        app::Session,
        draft::{Record, new_key},
        local::Connection,
    };
    use rune::{Env, Key, KeyEvent, Mods, Runtime};
    use std::fs;

    fn session(workspace: &str, user: &str, boot: &str) -> Session {
        Session {
            link: Connection {
                workspace: workspace.into(),
                boot: boot.into(),
                port: 1,
                key: "k".into(),
            },
            user: user.into(),
        }
    }

    fn state_with(profile: std::path::PathBuf, status: Status, commands: Sender<Command>) -> State {
        State {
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
            tasks: Default::default(),
            you: Default::default(),
            composer: Default::default(),
            messages: Default::default(),
            delivery: None,
            updates: None,
        }
    }

    fn focused_key(rt: &Runtime<State>) -> Option<String> {
        rt.elements()
            .into_iter()
            .find(|el| el.focused && !el.exiting)
            .and_then(|el| el.key)
    }

    fn member(id: &str, name: &str, agent: bool) -> Member {
        Member {
            id: id.into(),
            name: name.into(),
            handle: id.into(),
            agent,
            program: false,
        }
    }

    #[test]
    fn keyboard_search_queues_during_inflight_and_restores_focus_on_selection_and_unknown() {
        let profile = std::env::temp_dir().join(new_key().unwrap());
        fs::create_dir(&profile).unwrap();
        let s1 = session("ws-1", "u-1", "b-1");
        let existing_scope = s1.scope("existing-thread");
        let existing_draft = Record {
            text: "Keep me untouched".into(),
            key: None,
        };
        existing_scope.save(&profile, &existing_draft).unwrap();

        let (commands, requests) = mpsc::channel();
        let state = state_with(profile.clone(), Ok(s1.clone()), commands);
        let mut rt = Runtime::new(state, crate::view, (720., 580.), Env::new(false, 2.));
        rt.update(|s, tx| s.open_conversation(tx));
        rt.frame(1. / 60.);
        assert_eq!(focused_key(&rt).as_deref(), Some("conversation-search"));
        let elements = rt.elements();
        let rect = |key| {
            elements
                .iter()
                .find(|el| el.key.as_deref() == Some(key))
                .unwrap()
                .rect
        };
        let search_input = rect("conversation-search");
        let search_btn = rect("search-members");
        assert!(
            search_input[2] >= 200.
                && search_btn[2] >= 40.
                && search_btn[0] + search_btn[2] <= 720.,
            "search row layout broken: input={search_input:?} btn={search_btn:?}"
        );

        // Initial search is in flight; typing and pressing Enter queues a follow-up search.
        let Command::Conversation(_, Request::Search(initial), initial_reply) =
            requests.try_recv().unwrap()
        else {
            panic!("expected initial search");
        };
        assert_eq!(initial, "");
        rt.paste("Pat");
        let enter = KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        };
        rt.key(enter.clone());
        rt.key_up(enter.clone());
        rt.frame(1. / 60.);
        assert!(requests.try_recv().is_err());

        // Stale initial reply is discarded and the queued "Pat" search starts immediately.
        initial_reply
            .send(Ok(Output::Members(vec![member("a", "Ada", false)])))
            .unwrap();
        rt.update(|s, tx| assert!(s.poll_conversation(tx)));
        assert!(rt.state.conversation.results.is_empty());
        let Command::Conversation(_, Request::Search(queued), pat_reply) =
            requests.try_recv().unwrap()
        else {
            panic!("expected queued search");
        };
        assert_eq!(queued, "Pat");
        pat_reply
            .send(Ok(Output::Members(vec![
                member("p1", "Pat", false),
                member("p2", "Pat Bot", true),
            ])))
            .unwrap();
        rt.update(|s, tx| assert!(s.poll_conversation(tx)));
        rt.frame(1. / 60.);

        // Adding first member focuses the next result; adding the last focuses Create.
        rt.update(|s, tx| s.add_member(member("p1", "Pat", false), tx));
        rt.frame(1. / 60.);
        assert_eq!(focused_key(&rt).as_deref(), Some("add-member-p2"));
        rt.update(|s, tx| s.add_member(member("p2", "Pat Bot", true), tx));
        rt.frame(1. / 60.);
        assert_eq!(focused_key(&rt).as_deref(), Some("create-conversation"));

        // Removing focuses remaining selected, then re-appeared add button.
        rt.update(|s, tx| s.remove_member("p2", tx));
        rt.frame(1. / 60.);
        assert_eq!(focused_key(&rt).as_deref(), Some("remove-member-p1"));
        rt.update(|s, tx| s.remove_member("p1", tx));
        rt.frame(1. / 60.);
        assert_eq!(focused_key(&rt).as_deref(), Some("add-member-p1"));

        // Enter on title moves focus to search.
        rt.update(|_, tx| tx.focus("conversation-title", false));
        rt.frame(1. / 60.);
        rt.paste("Plans");
        rt.key(enter.clone());
        rt.key_up(enter);
        rt.frame(1. / 60.);
        assert_eq!(focused_key(&rt).as_deref(), Some("conversation-search"));

        // Unknown create locks out retries, focuses Cancel, and leaves existing drafts untouched.
        rt.update(|s, tx| s.add_member(member("p1", "Pat", false), tx));
        rt.update(|s, _| s.create_conversation());
        let Command::Conversation(_, Request::Create(members, title), create_reply) =
            requests.try_recv().unwrap()
        else {
            panic!("expected create request");
        };
        assert_eq!(members, vec!["p1"]);
        assert_eq!(title, "Plans");
        // Second click while creating does not emit another write.
        rt.update(|s, _| s.create_conversation());
        assert!(requests.try_recv().is_err());

        create_reply.send(Err(Failure::Unknown)).unwrap();
        rt.update(|s, tx| assert!(s.poll_conversation(tx)));
        rt.frame(1. / 60.);
        assert!(rt.state.conversation.unknown);
        assert!(!rt.state.conversation.ready());
        assert_eq!(focused_key(&rt).as_deref(), Some("cancel-conversation"));
        rt.update(|s, _| s.create_conversation());
        assert!(requests.try_recv().is_err());

        // Escape returns to Recent and restores focus to New conversation.
        let escape = KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        };
        rt.key(escape.clone());
        rt.key_up(escape);
        rt.frame(1. / 60.);
        assert!(!rt.state.conversation.open);
        assert_eq!(focused_key(&rt).as_deref(), Some("new-conversation"));

        // Confirmed create closes panel, opens the new thread, and leaves existing drafts untouched.
        rt.update(|s, tx| s.open_conversation(tx));
        let Command::Conversation(_, Request::Search(_), search_reply) =
            requests.try_recv().unwrap()
        else {
            panic!("expected search");
        };
        search_reply
            .send(Ok(Output::Members(vec![member("p1", "Pat", false)])))
            .unwrap();
        rt.update(|s, tx| assert!(s.poll_conversation(tx)));
        rt.update(|s, tx| s.add_member(member("p1", "Pat", false), tx));
        rt.update(|s, _| s.create_conversation());
        let Command::Conversation(_, Request::Create(_, _), ok_reply) =
            requests.try_recv().unwrap()
        else {
            panic!("expected create");
        };
        ok_reply
            .send(Ok(Output::Created("new-thread".into())))
            .unwrap();
        rt.update(|s, tx| assert!(s.poll_conversation(tx)));
        rt.frame(1. / 60.);
        assert!(!rt.state.conversation.open);
        assert!(rt.state.reader.is_thread("new-thread"));
        let Command::Read(_, Query::Window(id, Window::Latest), page_reply) =
            requests.try_recv().unwrap()
        else {
            panic!("expected initial window")
        };
        assert_eq!(id, "new-thread");
        let page = crate::reader::Page::parse(
            crate::local::json(r#"{"thread":{"id":"new-thread","computedTitle":"Pat"},"rows":[]}"#)
                .unwrap(),
            &id,
        )
        .unwrap();
        page_reply
            .send(Ok(crate::reader::Output::Page(page)))
            .unwrap();
        rt.update(|s, tx| assert!(s.poll_reader(tx)));
        rt.frame(1. / 60.);
        assert_eq!(focused_key(&rt).as_deref(), Some("message-draft"));

        assert_eq!(existing_scope.load(&profile).unwrap(), Some(existing_draft));
        fs::remove_dir_all(profile).unwrap();
    }

    #[test]
    fn suspend_preserves_same_identity_and_wipes_on_identity_change() {
        let profile = std::env::temp_dir().join(new_key().unwrap());
        fs::create_dir(&profile).unwrap();
        let s1 = session("ws-1", "u-1", "b-1");
        let (commands, requests) = mpsc::channel();
        let state = state_with(profile.clone(), Ok(s1.clone()), commands);
        let mut rt = Runtime::new(state, crate::view, (720., 580.), Env::new(false, 2.));
        rt.update(|s, tx| s.open_conversation(tx));
        let Command::Conversation(_, Request::Search(_), reply) = requests.try_recv().unwrap()
        else {
            panic!("expected search");
        };
        reply
            .send(Ok(Output::Members(vec![member("p1", "Pat", false)])))
            .unwrap();
        rt.update(|s, tx| assert!(s.poll_conversation(tx)));
        rt.update(|s, tx| s.add_member(member("p1", "Pat", false), tx));
        rt.state.conversation.title = TextEdit::new("Draft title");

        // Transient offline clears stale directory results while keeping form, then refreshes on reconnect.
        rt.state.suspend_conversation(&Err(crate::api::OFFLINE));
        assert!(rt.state.conversation.open);
        assert!(rt.state.conversation.results.is_empty());
        assert_eq!(rt.state.conversation.selected.len(), 1);
        let s1_reconnected = session("ws-1", "u-1", "b-2");
        rt.state.suspend_conversation(&Ok(s1_reconnected.clone()));
        rt.state.status = Ok(s1_reconnected);
        rt.state.resume_conversation();
        assert!(matches!(
            requests.try_recv(),
            Ok(Command::Conversation(_, Request::Search(_), _))
        ));

        // Different user or workspace identity wipes the panel completely.
        rt.state
            .suspend_conversation(&Ok(session("ws-1", "u-2", "b-2")));
        assert!(!rt.state.conversation.open);
        assert!(rt.state.conversation.selected.is_empty());
        assert!(rt.state.conversation.title.text.is_empty());

        fs::remove_dir_all(profile).unwrap();
    }
}
