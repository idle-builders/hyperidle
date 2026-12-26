use crate::design::controls::{Css, button, input};
use crate::{
    State,
    app::{Command, IDENTITY_CHANGED, Status},
    draft::Record,
    local::{Connection, json},
    reader::{Query, Window, object, post, string},
};
use rune::{Color, El, ScrollSpec, TextEdit, Tx, col, row, text};
use rune_http::{Client, Request as HttpRequest};
use rune_json::Value;
use std::{
    collections::{HashMap, HashSet},
    sync::mpsc::{self, Receiver, Sender, TryRecvError},
    time::Duration,
};

pub(crate) const MENTION_SEARCH_LIMIT: usize = 50;
const MENTION_RESULT_LIMIT: usize = 8;

#[derive(Clone, Debug, PartialEq)]
pub struct Member {
    pub(crate) id: String,
    pub(crate) name: String,
    handle: String,
    agent: bool,
    pub(crate) program: Option<&'static str>,
}

impl Member {
    #[cfg(test)]
    pub(crate) fn test_member(id: &str, name: &str, agent: bool) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            handle: id.into(),
            agent,
            program: None,
        }
    }

    #[cfg(test)]
    pub(crate) fn test_agent(id: &str, name: &str, handle: &str) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            handle: handle.into(),
            agent: true,
            program: None,
        }
    }

    pub(crate) fn program(program: &'static str) -> Self {
        Self {
            id: format!("program:{program}"),
            name: format!("@{program}"),
            handle: program.into(),
            agent: true,
            program: Some(program),
        }
    }

    pub(crate) fn mention_handle(&self) -> &str {
        &self.handle
    }

    pub(crate) fn mention_label(&self) -> String {
        if self.program.is_some() {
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
            if self.program.is_some() {
                "Program"
            } else if self.agent {
                "Agent"
            } else {
                "Person"
            }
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
    SearchAsk(String),
    Create(
        Vec<String>,
        String,
        Option<String>,
        crate::transport::WriteKey,
    ),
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
                        program: None,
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
                                program: Some(program),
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
                        (rank, member.program.is_some())
                    });
                    members.truncate(MENTION_RESULT_LIMIT);
                }
                Ok(Output::Members(members))
            }
            Self::SearchAsk(query) => search_ask(client, link, user, &query).map(Output::Members),
            Self::Create(members, title, team, key) => key
                .write(|| create(client, link, members, &title, team.as_deref()))
                .map(Output::Created),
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
                handle: id.into(),
                agent: true,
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

fn post_adjust_thread(client: &Client, link: &Connection, body: Value) -> Result<String, Failure> {
    let request = HttpRequest::post(format!("{}/api/actions/adjust_thread", link.endpoint))
        .header("X-API-Key", &link.key)
        .header("Content-Type", "application/json")
        .timeout(Duration::from_secs(5))
        .body(body.to_string().into_bytes());
    let response = crate::transport::send(client, &request).map_err(|_| Failure::Unknown)?;
    let status = response.status();
    if matches!(status, 400 | 401 | 403) {
        return Err(Failure::Unavailable);
    }
    if !matches!(status, 200 | 422) {
        return Err(Failure::Unknown);
    }
    let bytes = response
        .read_to_end_limited(8 * 1024 * 1024)
        .map_err(|_| Failure::Unknown)?;
    let data = std::str::from_utf8(&bytes)
        .ok()
        .and_then(json)
        .ok_or(Failure::Unknown)?;
    match (status, data.get("ok").and_then(Value::as_bool)) {
        (200, Some(true)) => data
            .get("data")
            .and_then(|data| data.get("thread"))
            .filter(|thread| {
                body.get("host").is_none_or(|host| {
                    string(host, "kind") == string(thread, "hostKind")
                        && string(host, "id") == string(thread, "hostId")
                })
            })
            .and_then(|thread| string(thread, "id"))
            .filter(|id| !id.trim().is_empty())
            .map(str::to_owned)
            .ok_or(Failure::Unknown),
        (422, Some(false)) => {
            let valid = data
                .get("problems")
                .and_then(Value::as_array)
                .is_some_and(|problems| {
                    !problems.is_empty()
                        && problems
                            .iter()
                            .all(|p| string(p, "code").is_some_and(|code| !code.trim().is_empty()))
                });
            Err(if valid {
                Failure::Unavailable
            } else {
                Failure::Unknown
            })
        }
        _ => Err(Failure::Unknown),
    }
}

pub fn create(
    client: &Client,
    link: &Connection,
    members: Vec<String>,
    title: &str,
    team: Option<&str>,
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
    if (unique.is_empty() && team.is_none())
        || team.is_some_and(|id| id.trim().is_empty())
        || title.encode_utf16().count() > 512
    {
        return Err(Failure::Unavailable);
    }
    let mut fields = vec![];
    if !unique.is_empty() {
        fields.push((
            "members".into(),
            Value::Array(unique.into_iter().map(Value::from).collect()),
        ));
    }
    if let Some(team) = team {
        fields.push((
            "host".into(),
            object([("kind", "team".into()), ("id", team.into())]),
        ));
    }
    if !title.is_empty() {
        fields.push(("title".into(), title.into()));
    }
    post_adjust_thread(client, link, Value::Object(fields))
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
    post_adjust_thread(client, link, Value::Object(fields))
}

#[derive(Default)]
pub struct Panel {
    key: crate::transport::WriteKey,
    pub open: bool,
    owner: Option<(String, String)>,
    search: TextEdit,
    title: TextEdit,
    pub(crate) team: Option<(String, String)>,
    pub(crate) question: Option<TextEdit>,
    results: Vec<Member>,
    selected: Vec<Member>,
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
            || self
                .question
                .as_ref()
                .is_some_and(|question| question.preedit().is_some())
    }

    fn is_ask(&self) -> bool {
        self.question.is_some()
    }

    pub(crate) fn ask_message(&self) -> Option<String> {
        let question = self.question.as_ref()?;
        let [target] = self.selected.as_slice() else {
            return None;
        };
        let body = question.text.trim();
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
        let Some(question) = &self.question else {
            return String::new();
        };
        let cleaned = question.text.trim().replace(['\r', '\n'], " ");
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
        let Some(question) = &self.question else {
            return false;
        };
        let prefix = self
            .selected
            .first()
            .and_then(|member| member.program)
            .map_or(0, |program| program.len() + 3);
        question.text.trim().encode_utf16().count() + prefix > 16_384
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
        if let Some(question) = &self.question {
            !question.is_composing()
                && self.selected.len() == 1
                && self.selected[0].agent
                && self
                    .ask_message()
                    .is_some_and(|message| crate::composer::valid_text(&message))
        } else {
            (self.team.is_some() || !self.selected.is_empty())
                && self.selected.iter().all(|m| m.program.is_none())
        }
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
        let creating = matches!(request, Request::Create(..) | Request::CreateAsk(..));
        let searching = match &request {
            Request::Search(query) | Request::SearchAsk(query) => Some(query.clone()),
            Request::Create(..) | Request::CreateAsk(..) | Request::SearchMentions(_) => None,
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
        let request = if panel.is_ask() {
            Request::SearchAsk(query)
        } else {
            Request::Search(query)
        };
        self.request_conversation(request);
    }

    fn add_member(&mut self, member: Member, tx: &mut Tx) {
        if self.conversation.creating || self.conversation.unknown {
            return;
        }
        if self.conversation.is_ask() {
            if !member.agent {
                return;
            }
            self.conversation.selected.clear();
            self.conversation.add(member);
            if self.conversation.ready() {
                tx.focus("create-conversation", false);
            } else if self
                .conversation
                .question
                .as_ref()
                .is_some_and(|q| q.text.trim().is_empty())
            {
                tx.focus("ask-question", false);
            } else {
                tx.focus("conversation-search", false);
            }
            return;
        }
        if member.program.is_some() {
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
        if !panel.ready() {
            return;
        }
        if panel.is_ask() {
            let target = panel.selected[0]
                .program
                .is_none()
                .then(|| panel.selected[0].id.clone());
            self.request_conversation(Request::CreateAsk(
                target,
                panel.ask_title(),
                panel.key.clone(),
            ));
        } else {
            self.request_conversation(Request::Create(
                panel
                    .selected
                    .iter()
                    .map(|member| member.id.clone())
                    .collect(),
                panel.title.text.clone(),
                panel.team.as_ref().map(|(id, _)| id.clone()),
                panel.key.clone(),
            ));
        }
    }

    pub fn start_conversation_with(&mut self, people: Vec<(String, String, bool)>, tx: &mut Tx) {
        if self.conversation.creating || self.conversation.unknown {
            return;
        }
        if !self.navigation.is_home() && !self.navigation.same_session(&self.status) {
            self.suspend_screens();
            return tx.clear_text_selection();
        }
        let Ok(session) = &self.status else {
            return;
        };
        if session.user.is_empty() {
            return;
        }
        let user = session.user.clone();
        if !self.go(
            crate::route::Page::NewConversation { team: None }.into(),
            tx,
        ) {
            return;
        }
        if self.conversation.open && !self.conversation.creating && !self.conversation.unknown {
            for (id, name, agent) in people {
                let (id, name) = (id.trim(), name.trim());
                if !id.is_empty() && !name.is_empty() && id != user {
                    self.conversation.add(Member {
                        id: id.into(),
                        name: name.into(),
                        handle: id.into(),
                        agent,
                        program: None,
                    });
                }
            }
        }
    }

    pub(crate) fn open_panel(&mut self, question: Option<TextEdit>, tx: &mut Tx) {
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
        let focus = if question.is_some() {
            "ask-question"
        } else {
            "conversation-search"
        };
        self.save_edit();
        tx.clear_text_selection();
        self.conversation = Panel {
            open: true,
            owner: Some(owner),
            question,
            ..Panel::default()
        };
        tx.focus(focus, false);
        self.search_members();
    }

    pub fn open_conversation(&mut self, tx: &mut Tx) {
        self.open_panel(None, tx);
    }

    pub fn new_conversation(&mut self, tx: &mut Tx) {
        self.go(
            crate::route::Page::NewConversation { team: None }.into(),
            tx,
        );
    }

    pub fn cancel_conversation(&mut self, tx: &mut Tx) {
        if !self.conversation.creating {
            // Asking from Find lies over the page; a new conversation is a page to leave.
            if !self.find.active
                && matches!(
                    self.navigation.places.history.current().page,
                    crate::route::Page::NewConversation { .. }
                )
                && !self.back(tx)
            {
                self.go_new(crate::route::Page::Conversations.into(), tx);
            }
            self.conversation = Panel::default();
            self.reader.refresh_now();
            tx.focus(
                if self.find.active {
                    "ask-from-find"
                } else {
                    "new-conversation"
                },
                false,
            );
        }
    }

    pub fn suspend_conversation(&mut self, next: &Status) {
        self.suspend_ask(next);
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
                let ask = panel.is_ask();
                panel.results = members
                    .into_iter()
                    .filter(|member| {
                        if ask {
                            member.agent
                        } else {
                            member.program.is_none()
                        }
                    })
                    .collect();
                if panel.results.is_empty() {
                    panel.notice = Some(if ask {
                        "No matching agents or programs."
                    } else {
                        "No matching people or agents."
                    });
                }
            }
            Ok(Output::Created(id)) => {
                let ask_text = self.conversation.ask_message();
                self.conversation = Panel::default();
                self.find.active = false;
                self.find.purge();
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
                self.navigate(Query::Window(id, Window::Latest));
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
                } else if panel.is_ask() {
                    "Agent search unavailable. Try again."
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
    let ask = panel.is_ask();
    let mut base = base.child(
        text(if ask {
            "Ask an agent or program"
        } else {
            "New conversation"
        })
        .color(Color::srgb(0x282622)),
    );
    if let Some((_, name)) = &panel.team {
        base = base.child(
            text(format!(
                "Team {name} · Everyone in the workspace can read this conversation."
            ))
            .key("conversation-team")
            .wrap(),
        );
    }
    if panel.creating {
        return base.child(
            text(if ask {
                "Starting question…"
            } else {
                "Creating conversation…"
            })
            .color(Color::srgb(0x655e53)),
        );
    }
    base = base.child(button("cancel-conversation", "Cancel").on_press(State::cancel_conversation));
    if let Some(notice) = panel.notice {
        base = base.child(
            text(notice)
                .key("conversation-notice")
                .color(Color::srgb(0x655e53))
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
        if let Some(question) = &panel.question
            && !question.text.trim().is_empty()
        {
            base = base.child(
                text(question.text.clone())
                    .color(Color::srgb(0x282622))
                    .wrap()
                    .select_text(),
            );
        }
        return base;
    }
    if let Some(question) = &panel.question {
        base = base.child(
            input(question, "ask-question", "Question")
                .on_edit_opt(|s: &mut State| {
                    (!s.conversation.creating && !s.conversation.unknown)
                        .then_some(&mut s.conversation.question)
                        .and_then(Option::as_mut)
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
                    .color(Color::srgb(0x655e53))
                    .wrap(),
            );
        }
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
                        if ask {
                            "Search agents and programs"
                        } else {
                            "Search people and agents"
                        },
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
        button(
            "create-conversation",
            if ask { "Ask" } else { "Create conversation" },
        )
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
            program: None,
        }
    }

    #[test]
    fn ask_requires_question_and_one_agent_and_blocks_duplicate_creation() {
        let mut panel = Panel {
            question: Some(TextEdit::default()),
            ..Default::default()
        };
        panel.add(member("agent", "Agent", true));
        assert!(!panel.ready());
        panel.question = Some(TextEdit::new("What changed?"));
        assert!(panel.ready());
        panel.creating = true;
        assert!(!panel.ready());
        panel.creating = false;
        panel.unknown = true;
        assert!(!panel.ready());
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
        let Command::Conversation(_, Request::Create(members, title, None, _), create_reply) =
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
        assert_eq!(focused_key(&rt).as_deref(), Some("retry-conversation"));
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
        let Command::Conversation(_, Request::Create(_, _, None, _), ok_reply) =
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
