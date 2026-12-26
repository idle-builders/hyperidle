#[path = "lifecycle.rs"]
mod lifecycle;
mod planning;
#[path = "work_requests.rs"]
mod requests;
#[path = "standards.rs"]
mod standards;
use crate::design::controls::{Css, button};
use crate::route::{AppRef, Page, Route};
use crate::sidebar_lists::TaskRow;
use crate::{
    State,
    app::Session,
    local::{Connection, json},
    navigation::{self, Destination, Pending, Request},
    reader::{object, string},
};
use rune::{Color, El, Key, Mods, ScrollSpec, TextEdit, TextStyle, Tx, col, el, row, text};
use rune_http::{Client, Request as HttpRequest};
use rune_json::Value;
use std::{collections::HashSet, time::Duration};

const MAX_DEPTH: usize = 32;
const INK: u32 = 0x282622;
const MUTED: u32 = 0x655e53;
const UNAVAILABLE: &str = "Work unavailable. Try again.";
const ACCESS_DENIED: &str = "Work access unavailable.";
const ITEM_UNAVAILABLE: &str = "Work item unavailable.";

#[derive(Clone, Debug, PartialEq, Eq)]
struct Team {
    id: String,
    name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TaskState {
    Proposed,
    Accepted,
    Hold,
    InProgress,
    Blocked,
    Review,
    Done,
    Killed,
}

impl TaskState {
    fn parse(raw: &str) -> Option<Self> {
        match raw {
            "proposed" => Some(Self::Proposed),
            "accepted" => Some(Self::Accepted),
            "hold" => Some(Self::Hold),
            "in_progress" => Some(Self::InProgress),
            "blocked" => Some(Self::Blocked),
            "review" => Some(Self::Review),
            "done" => Some(Self::Done),
            "killed" => Some(Self::Killed),
            _ => None,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Proposed => "Proposed",
            Self::Accepted => "Accepted",
            Self::Hold => "On hold",
            Self::InProgress => "In progress",
            Self::Blocked => "Blocked",
            Self::Review => "In review",
            Self::Done => "Done",
            Self::Killed => "Cancelled",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Need {
    Stuck,
    Input,
    Review,
}

impl Need {
    fn parse(value: Option<&Value>) -> Option<Option<Self>> {
        match value {
            None | Some(Value::Null) => Some(None),
            Some(Value::String(raw)) => match raw.as_str() {
                "stuck" => Some(Some(Self::Stuck)),
                "input" => Some(Some(Self::Input)),
                "review" => Some(Some(Self::Review)),
                _ => None,
            },
            _ => None,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Stuck => "Stuck",
            Self::Input => "Needs input",
            Self::Review => "Needs review",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Paused {
    Hold,
    Stopped,
}

impl Paused {
    fn parse(value: Option<&Value>) -> Option<Option<Self>> {
        match value {
            None | Some(Value::Null) => Some(None),
            Some(Value::String(raw)) => match raw.as_str() {
                "hold" => Some(Some(Self::Hold)),
                "stopped" => Some(Some(Self::Stopped)),
                _ => None,
            },
            _ => None,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Hold => "Paused (hold)",
            Self::Stopped => "Stopped",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CriterionBy {
    Check,
    Review,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CriterionState {
    Open,
    Met,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Criterion {
    what: String,
    by: CriterionBy,
    state: CriterionState,
    how: Option<String>,
}

impl Criterion {
    fn parse(value: &Value) -> Option<Self> {
        let _id = string(value, "id")?;
        let what = non_empty(string(value, "what")?)?;
        let by = match string(value, "by")? {
            "check" => CriterionBy::Check,
            "review" => CriterionBy::Review,
            _ => return None,
        };
        let state = match string(value, "state")? {
            "open" => CriterionState::Open,
            "met" => CriterionState::Met,
            "failed" => CriterionState::Failed,
            _ => return None,
        };
        let how = nullable_text(value, "how")?;
        Some(Self {
            what,
            by,
            state,
            how,
        })
    }

    fn display(&self) -> String {
        let state = match self.state {
            CriterionState::Open => "Open",
            CriterionState::Met => "Met",
            CriterionState::Failed => "Failed",
        };
        let by = match self.by {
            CriterionBy::Check => "Checks itself",
            CriterionBy::Review => "Review",
        };
        match &self.how {
            Some(how) => format!("[{state}] {} · {by} · {how}", self.what),
            None => format!("[{state}] {} · {by}", self.what),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReasonKind {
    DecisionMade,
    DecisionWaiting,
    AssumptionHeld,
    AssumptionOpen,
    AssumptionBroke,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Reason {
    kind: ReasonKind,
    what: String,
    why: Option<String>,
}

impl Reason {
    fn parse(value: &Value) -> Option<Self> {
        let _id = string(value, "id")?;
        let what = non_empty(string(value, "what")?)?;
        let kind = match (string(value, "kind")?, string(value, "state")?) {
            ("decision", "made") => ReasonKind::DecisionMade,
            ("decision", "waiting") => ReasonKind::DecisionWaiting,
            ("assumption", "held") => ReasonKind::AssumptionHeld,
            ("assumption", "open") => ReasonKind::AssumptionOpen,
            ("assumption", "broke") => ReasonKind::AssumptionBroke,
            _ => return None,
        };
        let why = nullable_text(value, "why")?;
        Some(Self { kind, what, why })
    }

    fn display(&self) -> String {
        let prefix = match self.kind {
            ReasonKind::DecisionMade => "Decision (made)",
            ReasonKind::DecisionWaiting => "Decision (waiting)",
            ReasonKind::AssumptionHeld => "Assumption (held)",
            ReasonKind::AssumptionOpen => "Assumption (open)",
            ReasonKind::AssumptionBroke => "Assumption (broke)",
        };
        match &self.why {
            Some(why) => format!("{prefix}: {} — {why}", self.what),
            None => format!("{prefix}: {}", self.what),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct OpenBelow {
    input: u64,
    review: u64,
}

impl OpenBelow {
    fn parse(value: &Value) -> Option<Self> {
        Some(Self {
            input: value.get("input")?.as_u64()?,
            review: value.get("review")?.as_u64()?,
        })
    }

    fn summary(self) -> Option<String> {
        let mut parts = Vec::new();
        if self.input > 0 {
            parts.push(format!("{} needs input", self.input));
        }
        if self.review > 0 {
            parts.push(format!("{} needs review", self.review));
        }
        (!parts.is_empty()).then(|| parts.join(" · "))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct TaskSummary {
    archived: bool,
    id: String,
    title: String,
    team_id: String,
    state: TaskState,
    paused: Option<Paused>,
    need: Option<Need>,
    owner_id: Option<String>,
}

impl TaskSummary {
    fn parse(value: &Value) -> Option<Self> {
        Some(Self {
            archived: nullable_id(value, "archivedAt")?.is_some(),
            id: non_empty(string(value, "id")?)?,
            title: non_empty(string(value, "title")?)?,
            team_id: non_empty(string(value, "teamId")?)?,
            state: TaskState::parse(string(value, "state")?)?,
            paused: Paused::parse(value.get("paused"))?,
            need: Need::parse(value.get("need"))?,
            owner_id: nullable_id(value, "ownerAgentId")?,
        })
    }

    fn status_line(&self) -> String {
        let mut parts = vec![self.state.label()];
        if let Some(paused) = self.paused {
            parts.push(paused.label());
        }
        if let Some(need) = self.need {
            parts.push(need.label());
        }
        parts.join(" · ")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PartNode {
    task: TaskSummary,
    open_below: OpenBelow,
    children: Vec<PartNode>,
}

impl PartNode {
    fn parse(value: &Value, depth: usize, seen: &mut HashSet<String>) -> Option<Self> {
        if depth > MAX_DEPTH {
            return None;
        }
        let task = TaskSummary::parse(value)?;
        if !seen.insert(task.id.clone()) {
            return None;
        }
        let open_below = OpenBelow::parse(value.get("openBelow")?)?;
        let raw_children = value.get("children")?.as_array()?;
        let mut children = Vec::with_capacity(raw_children.len());
        for child in raw_children {
            children.push(Self::parse(child, depth + 1, seen)?);
        }
        Some(Self {
            task,
            open_below,
            children,
        })
    }

    fn find_title(&self, id: &str) -> Option<&str> {
        if self.task.id == id {
            return Some(&self.task.title);
        }
        self.children.iter().find_map(|child| child.find_title(id))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct TaskDetail {
    workflow: Option<(String, Option<String>)>,
    active_run_owner: bool,
    task: TaskSummary,
    owner_name: Option<String>,
    updated_at: Option<String>,
    description: Option<String>,
    description_html: bool,
    thread_id: String,
    review_message_id: Option<String>,
    done_when: Vec<Criterion>,
    reasons: Vec<Reason>,
    dependencies: Vec<String>,
    notes: Option<String>,
    outcome: Option<String>,
    ancestors: Vec<TaskSummary>,
    children: Vec<PartNode>,
    open_below: OpenBelow,
    attachments: Vec<String>,
    source_document: Option<String>,
}

impl TaskDetail {
    fn owner_label(&self) -> &str {
        match (&self.task.owner_id, &self.owner_name) {
            (None, _) => "Unassigned",
            (Some(_), Some(name)) => name.as_str(),
            (Some(_), None) => "Owner name unavailable",
        }
    }

    fn thread_label(&self) -> &str {
        "Thread title unavailable"
    }

    fn parse(data: &Value, requested_id: &str) -> Option<Self> {
        let raw_task = data.get("task")?;
        let task = TaskSummary::parse(raw_task)?;
        if task.id != requested_id {
            return None;
        }
        let thread_id = non_empty(string(raw_task, "threadId")?)?;
        if let Some(outer_thread) = data.get("threadId")
            && outer_thread.as_str() != Some(thread_id.as_str())
        {
            return None;
        }
        let description_html = match raw_task.get("descriptionFormat") {
            None | Some(Value::Null) => false,
            Some(Value::String(fmt)) if fmt == "markdown" => false,
            Some(Value::String(fmt)) if fmt == "html" => true,
            _ => return None,
        };
        let description = match raw_task.get("description") {
            Some(Value::String(raw)) if description_html => Some(raw.clone()),
            _ => nullable_text(raw_task, "description")?,
        };
        let updated_at = nullable_text(raw_task, "updatedAt")?;
        let notes = nullable_text(raw_task, "notes")?;
        let outcome = nullable_text(raw_task, "outcomeSummary")?;
        let done_when = raw_task
            .get("doneWhen")?
            .as_array()?
            .iter()
            .map(Criterion::parse)
            .collect::<Option<Vec<_>>>()?;
        let reasons = raw_task
            .get("reasons")?
            .as_array()?
            .iter()
            .map(Reason::parse)
            .collect::<Option<Vec<_>>>()?;
        let dependencies = parse_dependencies(raw_task.get("dependencies"))?;
        let mut seen_ancestors = HashSet::new();
        seen_ancestors.insert(task.id.clone());
        let mut ancestors = Vec::new();
        for item in data.get("ancestors")?.as_array()? {
            let summary = TaskSummary::parse(item)?;
            if !seen_ancestors.insert(summary.id.clone()) {
                return None;
            }
            ancestors.push(summary);
        }
        let open_below = OpenBelow::parse(data.get("openBelow")?)?;
        let mut seen_parts = HashSet::new();
        seen_parts.insert(task.id.clone());
        let mut children = Vec::new();
        for child in data.get("children")?.as_array()? {
            children.push(PartNode::parse(child, 1, &mut seen_parts)?);
        }
        let attachments = match data.get("attachments") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(items)) => items
                .iter()
                .map(|v| non_empty(v.as_str()?))
                .collect::<Option<Vec<_>>>()?,
            _ => return None,
        };
        let in_review = task.state == TaskState::Review;
        Some(Self {
            task,
            active_run_owner: false,
            owner_name: None,
            updated_at,
            description,
            description_html,
            thread_id,
            workflow: nullable_id(raw_task, "workflowId")?
                .map(|id| (id, string(raw_task, "workflowStepId").and_then(non_empty))),
            review_message_id: in_review
                .then_some(nullable_id(raw_task, "reviewMessageId")?)
                .flatten(),
            done_when,
            reasons,
            dependencies,
            notes,
            outcome,
            ancestors,
            children,
            open_below,
            attachments,
            source_document: nullable_id(raw_task, "sourceDocumentId")?,
        })
    }
}

fn non_empty(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn nullable_text(value: &Value, key: &str) -> Option<Option<String>> {
    match value.get(key) {
        None | Some(Value::Null) => Some(None),
        Some(Value::String(raw)) => Some(non_empty(raw)),
        _ => None,
    }
}

fn nullable_id(value: &Value, key: &str) -> Option<Option<String>> {
    match value.get(key) {
        None | Some(Value::Null) => Some(None),
        Some(Value::String(raw)) => Some(Some(non_empty(raw)?)),
        _ => None,
    }
}

fn parse_dependencies(value: Option<&Value>) -> Option<Vec<String>> {
    let raw = match value {
        None | Some(Value::Null) => return Some(Vec::new()),
        Some(Value::String(raw)) if raw.trim().is_empty() => return Some(Vec::new()),
        Some(Value::String(raw)) => raw,
        _ => return None,
    };
    let parsed = json(raw)?;
    let items = parsed.as_array()?;
    let mut seen = HashSet::new();
    let mut deps = Vec::new();
    for item in items {
        let id = non_empty(item.as_str()?)?;
        if seen.insert(id.clone()) {
            deps.push(id);
        }
    }
    Some(deps)
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ApiError {
    Access,
    Denied,
    Stale,
    /// This write key already made a different change.
    Repeated,
    Refused,
    Unavailable,
    Invalid,
}

pub(crate) fn action(
    client: &Client,
    link: &Connection,
    name: &str,
    body: Value,
) -> Result<Value, ApiError> {
    let request = HttpRequest::post(format!("{}/api/actions/{name}", link.endpoint))
        .header("X-API-Key", &link.key)
        .header("Content-Type", "application/json")
        .timeout(Duration::from_secs(5))
        .body(body.to_string().into_bytes());
    let response = crate::transport::send(client, &request).map_err(|_| ApiError::Unavailable)?;
    let status = response.status();
    if matches!(status, 401 | 403) {
        return Err(ApiError::Access);
    }
    if status == 400 {
        return Err(ApiError::Refused);
    }
    if !matches!(status, 200 | 422) {
        return Err(ApiError::Unavailable);
    }
    let bytes = response
        .read_to_end_limited(8 * 1024 * 1024)
        .map_err(|_| ApiError::Invalid)?;
    let data = std::str::from_utf8(&bytes)
        .ok()
        .and_then(json)
        .ok_or(ApiError::Invalid)?;
    match (status, data.get("ok").and_then(Value::as_bool)) {
        (200, Some(true)) => data.get("data").cloned().ok_or(ApiError::Invalid),
        (422, Some(false)) => {
            let problems = data
                .get("problems")
                .and_then(Value::as_array)
                .filter(|p| !p.is_empty() && p.iter().all(|item| string(item, "code").is_some()))
                .ok_or(ApiError::Invalid)?;
            if problems
                .iter()
                .any(|p| string(p, "code") == Some("no_person"))
            {
                Err(ApiError::Access)
            } else if problems.iter().any(|p| string(p, "code") == Some("stale")) {
                Err(ApiError::Stale)
            } else if problems
                .iter()
                .any(|p| matches!(string(p, "code"), Some("not_found" | "forbidden")))
            {
                Err(ApiError::Denied)
            } else if problems
                .iter()
                .any(|p| string(p, "code") == Some("write_key_reused"))
            {
                Err(ApiError::Repeated)
            } else {
                Err(ApiError::Refused)
            }
        }
        _ => Err(ApiError::Invalid),
    }
}

#[derive(Default)]
pub struct Panel {
    again: navigation::Again<Output>,
    requests: requests::Panel,
    planning: Option<planning::Draft>,
    pub(crate) references: crate::references::Panel,
    lifecycle: lifecycle::Panel,
    edit: TextEdit,
    adding: Option<standards::Adding>,
    saving: bool,
    teams: Vec<Team>,
    selected: Option<String>,
    detail: Option<TaskDetail>,
    pending: Option<Pending<Output>>,
    notice: Option<&'static str>,
    followed: Option<bool>,
    follow_pending: Option<Pending<crate::watching::FollowResult>>,
    follow_notice: Option<&'static str>,
}

impl Panel {
    pub(crate) fn opened_task(&self) -> Option<&str> {
        let id = self.selected.as_deref()?;
        self.detail.as_ref().filter(|d| d.task.id == id).map(|_| id)
    }

    /// A save is in flight or unconfirmed, so the screen stays.
    pub(crate) fn held(&self) -> bool {
        self.writing()
            || self
                .planning
                .as_ref()
                .is_some_and(planning::Draft::is_locked)
    }

    /// What is being written on the open task, not sent yet.
    pub(crate) fn draft(&self) -> &str {
        &self.edit.text
    }

    pub(crate) fn set_draft(&mut self, draft: &str) {
        self.edit = TextEdit::new(draft);
    }

    pub(crate) fn reread(&mut self) {
        self.again.ask();
    }
    /// What a change on screen made stale before it arrived.
    fn put_off(&mut self) {
        self.again.put_off();
    }
    pub(crate) fn topics(&self) -> Vec<String> {
        let Some(id) = &self.selected else {
            return Vec::new();
        };
        let mut topics = vec![format!("task:{id}"), "users".into()];
        if let Some(detail) = &self.detail {
            if let Some(root) = detail.ancestors.first().filter(|a| a.id != *id) {
                topics.push(format!("task:{}", root.id));
            }
            topics.push(format!("thread:{}", detail.thread_id));
        }
        topics
    }

    #[cfg(test)]
    pub(crate) fn set_test_task(&mut self, id: &str, root: Option<&str>, thread: &str) {
        let summary = |id: &str| TaskSummary {
            archived: false,
            id: id.into(),
            title: id.into(),
            team_id: "team".into(),
            state: TaskState::InProgress,
            paused: None,
            need: None,
            owner_id: None,
        };
        self.selected = Some(id.into());
        self.detail = Some(TaskDetail {
            workflow: None,
            active_run_owner: false,
            task: summary(id),
            owner_name: None,
            updated_at: None,
            description: None,
            description_html: false,
            thread_id: thread.into(),
            review_message_id: None,
            done_when: vec![],
            reasons: vec![],
            dependencies: vec![],
            notes: None,
            outcome: None,
            ancestors: root.into_iter().map(summary).collect(),
            children: vec![],
            open_below: OpenBelow::default(),
            attachments: vec![],
            source_document: None,
        });
    }
    fn refresh_blocked(&self) -> bool {
        self.pending.is_some()
            || self.writing()
            || self.planning.is_some()
            || self.follow_pending.is_some()
            || self.notice.is_some()
            || (self.selected.is_some() && self.detail.is_none())
    }
    fn writing(&self) -> bool {
        self.saving || self.lifecycle.writing()
    }
    fn clear_follow(&mut self) {
        self.requests = Default::default();
        self.followed = None;
        self.follow_pending = None;
        self.follow_notice = None;
    }

    fn deny_access(&mut self, tx: &mut Tx) {
        self.references = Default::default();
        self.teams.clear();
        self.selected = None;
        self.detail = None;
        self.edit = TextEdit::default();
        self.lifecycle = Default::default();
        self.planning = None;
        self.pending = None;
        self.clear_follow();
        self.notice = Some(ACCESS_DENIED);
        tx.clear_text_selection();
        tx.focus("work-back", false);
    }
}

struct Load {
    id: String,
    need_teams: bool,
}

enum Output {
    Saved(TaskDetail),
    SaveFailed(&'static str),
    Detail(TaskDetail, Vec<Team>),
    ItemDenied(String),
    AccessDenied,
}

fn parse_teams(data: &Value) -> Option<Vec<Team>> {
    let raw_teams = data.get("user")?.get("teams")?.as_array()?;
    let mut seen = HashSet::new();
    let mut teams = Vec::new();
    for item in raw_teams {
        let id = string(item, "id").and_then(non_empty)?;
        let name = string(item, "name").and_then(non_empty)?;
        if seen.insert(id.clone()) {
            teams.push(Team { id, name });
        }
    }
    Some(teams)
}

/// A task names its owner only by id. The owner's row has the name, and says
/// whether it is a run that is still going.
fn read_owner(client: &Client, link: &Connection, detail: &mut TaskDetail) {
    let Some(id) = detail.task.owner_id.clone() else {
        return;
    };
    let body = object([
        ("ids", Value::Array(vec![id.as_str().into()])),
        ("limit", 1u64.into()),
    ]);
    let Ok(users) = action(client, link, "search_users", body) else {
        return;
    };
    let Some(user) = users
        .as_array()
        .and_then(|users| users.iter().find(|u| string(u, "id") == Some(&id)))
    else {
        return;
    };
    detail.owner_name = string(user, "name")
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned);
    detail.active_run_owner = crate::task_api::runs(user);
}

impl Request for Load {
    type Output = Output;

    fn run(self, client: &Client, session: &Session) -> navigation::Result<Output> {
        let id = self.id;
        match action(
            client,
            &session.link,
            "open_task",
            object([("id", id.clone().into())]),
        ) {
            Ok(data) => {
                let Some(mut d) = TaskDetail::parse(&data, &id) else {
                    return Err("Unexpected task response.");
                };
                read_owner(client, &session.link, &mut d);
                let teams = if self.need_teams {
                    action(client, &session.link, "open_user", object([]))
                        .ok()
                        .and_then(|u| parse_teams(&u))
                        .unwrap_or_default()
                } else {
                    Vec::new()
                };
                Ok(Output::Detail(d, teams))
            }
            Err(ApiError::Access) => Ok(Output::AccessDenied),
            Err(ApiError::Denied) => Ok(Output::ItemDenied(id)),
            Err(ApiError::Invalid) => Err("Unexpected task response."),
            Err(
                ApiError::Stale | ApiError::Repeated | ApiError::Refused | ApiError::Unavailable,
            ) => Err(UNAVAILABLE),
        }
    }
}

impl State {
    fn follow_work(&mut self) {
        if self.navigation.destination != Destination::Work {
            return;
        }
        if !self.navigation.same_session(&self.status) {
            self.suspend_screens();
            return;
        }
        let p = &mut self.navigation.work;
        if p.follow_pending.is_some() {
            return;
        }
        p.follow_notice = None;
        if let (Some(detail), Ok(session), Some(commands)) =
            (&p.detail, &self.status, &self.commands)
        {
            p.follow_pending = navigation::dispatch(
                commands,
                session,
                crate::watching::Follow(detail.task.id.clone(), p.followed.map(|f| !f)),
            );
        }
        if p.follow_pending.is_none() {
            p.follow_notice = Some("Following unavailable. Refresh and try again.");
        }
    }
    pub(crate) fn reload_work(&mut self) {
        if self.navigation.destination != Destination::Work {
            return;
        }
        if !self.navigation.same_session(&self.status) {
            self.suspend_screens();
            return;
        }
        let p = &mut self.navigation.work;
        let Some(id) = p.selected.clone() else {
            return;
        };
        if p.writing() {
            return;
        }
        self.navigation.marked_open = None;
        p.put_off();
        p.references = Default::default();
        p.pending = None;
        p.lifecycle = Default::default();
        p.saving = false;
        p.notice = None;
        p.detail = None;
        p.clear_follow();
        let need_teams = p.teams.is_empty();
        if let (Ok(session), Some(commands)) = (&self.status, &self.commands) {
            p.pending = navigation::dispatch(commands, session, Load { id, need_teams });
        }
        if p.pending.is_none() {
            p.notice = Some(UNAVAILABLE);
        }
    }

    /// The task under the address, so that its parts keep its address.
    fn part_route(&self, id: String) -> Route {
        let p = &self.navigation.work;
        let root = p
            .detail
            .as_ref()
            .filter(|d| p.selected.as_deref() == Some(d.task.id.as_str()))
            .map(|d| d.ancestors.first().map_or(&d.task.id, |a| &a.id).clone());
        match root {
            Some(root) if root != id => Page::Task {
                id: root,
                part: Some(id),
            }
            .into(),
            _ => Route::task(id),
        }
    }

    pub(crate) fn open_work_task(&mut self, id: String, tx: &mut Tx) {
        if self.navigation.work.planning.is_some() || self.navigation.work.writing() {
            return;
        }
        self.navigation.work.edit = TextEdit::default();
        self.navigation.work.saving = false;
        self.navigation.work.selected = Some(id);
        tx.clear_text_selection();
        tx.focus("work-list", false);
        self.reload_work();
    }

    fn close_work_detail(&mut self, tx: &mut Tx) {
        if self.navigation.work.held() {
            return;
        }
        if !self.navigation.same_session(&self.status) {
            self.suspend_screens();
            tx.clear_text_selection();
            return;
        }
        if !self.back(tx) {
            self.go_new(Page::Conversations.into(), tx);
        }
    }

    pub(crate) fn reread_work(&mut self, tx: &mut Tx) -> bool {
        let p = &mut self.navigation.work;
        if p.refresh_blocked() {
            p.put_off();
            return false;
        }
        let (Ok(session), Some(commands), Some(id)) = (&self.status, &self.commands, &p.selected)
        else {
            return false;
        };
        let Some(Ok(output)) = p.again.poll(commands, session, || Load {
            id: id.clone(),
            need_teams: p.teams.is_empty(),
        }) else {
            return false;
        };
        match output {
            Output::Detail(mut detail, teams) if p.selected.as_deref() == Some(&detail.task.id) => {
                if p.teams.is_empty() && !teams.is_empty() {
                    p.teams = teams;
                }
                if let Some(old) = &p.detail {
                    if detail.owner_name.is_none() && detail.task.owner_id == old.task.owner_id {
                        detail.owner_name = old.owner_name.clone();
                        detail.active_run_owner = old.active_run_owner;
                    }
                    // Reloading documents would close the one being read; pick them up after.
                    // The same reload would move focus off a document button.
                    if p.references.selected.is_some()
                        || tx.focused().is_some_and(|k| k.starts_with("reference-"))
                    {
                        detail.attachments = old.attachments.clone();
                        detail.source_document = old.source_document.clone();
                    }
                }
                if p.detail.as_ref() == Some(&detail) {
                    return false;
                }
                let ids =
                    crate::references::ids(&detail.attachments, detail.source_document.as_deref());
                let refs_changed = p.detail.as_ref().is_some_and(|d| {
                    d.attachments != detail.attachments
                        || d.source_document != detail.source_document
                });
                p.detail = Some(detail);
                if refs_changed {
                    self.load_references(ids);
                }
            }
            Output::ItemDenied(id) if p.selected.as_deref() == Some(&id) => {
                p.detail = None;
                p.clear_follow();
                p.notice = Some(ITEM_UNAVAILABLE);
                tx.clear_text_selection();
            }
            Output::AccessDenied => p.deny_access(tx),
            _ => return false,
        }
        true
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
        // Before any reply is taken: a refresh read before a change must not replace its result.
        let p = &mut self.navigation.work;
        if p.refresh_blocked() {
            p.put_off();
        }
        let mut changed = self.poll_references() | lifecycle::poll(self) | planning::poll(self);
        changed |= requests::poll(&mut self.navigation.work);
        let p = &mut self.navigation.work;
        if let Some(follow) = Pending::poll(
            &mut p.follow_pending,
            "Follow may not have changed. Refresh and try again.",
        ) {
            changed = true;
            match follow {
                Ok(crate::watching::FollowResult::State(id, enabled)) => {
                    if p.selected.as_deref() == Some(id.as_str()) {
                        p.followed = Some(enabled);
                        p.follow_notice = None;
                    }
                }
                Ok(crate::watching::FollowResult::AccessDenied) => {
                    p.deny_access(tx);
                    return true;
                }
                Err(message) => p.follow_notice = Some(message),
            }
        }
        let Some(result) = Pending::poll(&mut p.pending, UNAVAILABLE) else {
            return changed;
        };
        let was_saving = std::mem::take(&mut p.saving);
        match result {
            Ok(Output::Saved(mut detail)) => {
                if p.selected.as_deref() == Some(detail.task.id.as_str()) {
                    if let Some(old) = p
                        .detail
                        .as_ref()
                        .filter(|d| d.task.owner_id == detail.task.owner_id)
                        && detail.owner_name.is_none()
                    {
                        detail.owner_name = old.owner_name.clone();
                        detail.active_run_owner = old.active_run_owner;
                    }
                    p.edit = TextEdit::default();
                    p.adding = None;
                    p.detail = Some(detail);
                    p.notice = None;
                }
            }
            Ok(Output::SaveFailed(message)) => {
                p.notice = Some(message);
            }
            Ok(Output::Detail(detail, teams)) => {
                if p.teams.is_empty() && !teams.is_empty() {
                    p.teams = teams;
                }
                if p.selected.as_deref() == Some(detail.task.id.as_str()) {
                    let ids = crate::references::ids(
                        &detail.attachments,
                        detail.source_document.as_deref(),
                    );
                    p.lifecycle.unlock();
                    p.clear_follow();
                    let id = detail.task.id.clone();
                    // A part's own address leads to its task.
                    if let Some(top) = detail.ancestors.first() {
                        let history = &mut self.navigation.places.history;
                        if matches!(&history.current().page, Page::Task { id: cur, .. } if cur == &id)
                        {
                            history.replace(
                                Page::Task {
                                    id: top.id.clone(),
                                    part: Some(id.clone()),
                                }
                                .into(),
                            );
                        }
                    }
                    p.detail = Some(detail);
                    p.notice = None;
                    if let (Ok(session), Some(commands)) = (&self.status, &self.commands) {
                        p.follow_pending = navigation::dispatch(
                            commands,
                            session,
                            crate::watching::Follow(id, None),
                        );
                    }
                    self.load_references(ids);
                }
            }
            Ok(Output::ItemDenied(id)) => {
                if p.selected.as_deref() == Some(id.as_str()) {
                    p.edit = TextEdit::default();
                    p.detail = None;
                    p.clear_follow();
                }
                p.notice = Some(ITEM_UNAVAILABLE);
                tx.clear_text_selection();
            }
            Ok(Output::AccessDenied) => p.deny_access(tx),
            Err(message) => {
                if !was_saving {
                    p.detail = None;
                    p.clear_follow();
                }
                p.notice = Some(message);
            }
        }
        true
    }
}

fn line(label: &str, value: impl AsRef<str>) -> El {
    text(format!("{label}: {}", value.as_ref()))
        .color(Color::srgb(INK))
        .wrap()
}

fn heading(title: impl Into<String>) -> El {
    text(title.into())
        .font(TextStyle::new(15., 650.))
        .color(Color::srgb(INK))
        .wrap()
}

fn muted(copy: impl Into<String>) -> El {
    text(copy.into()).color(Color::srgb(MUTED)).wrap()
}

fn append_parts(mut container: El, parts: &[PartNode], depth: usize) -> El {
    let indent = if depth == 0 {
        String::new()
    } else {
        format!("{}↳ ", "  ".repeat(depth))
    };
    for part in parts {
        let id = part.task.id.clone();
        let mut label = format!("{indent}{} · {}", part.task.title, part.task.status_line());
        if let Some(open) = part.open_below.summary() {
            label.push_str(" · ");
            label.push_str(&open);
        }
        container = container.child(button(format!("work-part-{id}"), &label).on_press(
            move |s: &mut State, tx: &mut Tx| {
                let route = s.part_route(id.clone());
                s.go(route, tx);
            },
        ));
        container = append_parts(container, &part.children, depth + 1);
    }
    container
}

/// The top-level tasks, as the sidebar has read them.
fn roots(state: &State) -> Vec<TaskRow<'_>> {
    let tasks = state.sidebar.as_ref().and_then(|s| s.data.tasks());
    tasks
        .into_iter()
        .flatten()
        .filter(|t| t.parent_id.is_none())
        .collect()
}

fn known_title<'a>(state: &'a State, detail: &'a TaskDetail, id: &str) -> Option<&'a str> {
    detail
        .ancestors
        .iter()
        .find(|t| t.id == id)
        .map(|t| t.title.as_str())
        .or_else(|| detail.children.iter().find_map(|c| c.find_title(id)))
        .or_else(|| roots(state).iter().find(|t| t.id == id).map(|t| t.title))
}

// Leaving drops the pending save, which cancels it while it is still queued.
fn close_work(s: &mut State, tx: &mut Tx) {
    if !s.navigation.work.writing() {
        s.close_screen(tx);
    }
}

pub fn view(state: &State, base: El) -> El {
    let p = &state.navigation.work;
    let ink = Color::srgb(INK);
    let mut page = base
        .on_key_preview(|s: &mut State, e, tx| {
            if matches!(e.key, Key::Escape) && e.mods == Mods::default() {
                if let Some(handled) = planning::on_escape(s) {
                    return handled;
                }
                if s.navigation.work.edit.preedit().is_none() {
                    if s.navigation.work.references.selected.is_some() {
                        s.close_reference(tx);
                    } else if s.navigation.work.selected.is_some()
                        || s.navigation.work.detail.is_some()
                    {
                        s.close_work_detail(tx);
                    } else {
                        close_work(s, tx);
                    }
                    return true;
                }
            }
            false
        })
        .child(button("work-back", "Back").on_press(close_work))
        .child(text("Work").font(TextStyle::new(19., 650.)).color(ink));
    if let Some(message) = p.lifecycle.message() {
        page = page.child(muted(message));
    }
    if let Some(message) = p.notice {
        page = page.child(muted(message));
        if p.pending.is_none() && p.selected.is_some() && message != ITEM_UNAVAILABLE {
            page = page.child(
                button("work-retry", "Retry")
                    .press_on_return()
                    .on_press(State::reload_work),
            );
        }
    } else if p.pending.is_some() {
        page = page.child(muted(if p.saving {
            "Saving…"
        } else {
            "Loading task…"
        }));
    }
    if p.planning.is_some() {
        return planning::view(state, page);
    }
    page = planning::view(state, page);
    let mut body = col().gap(8.).w_full();
    if p.selected.is_some() {
        body = body.child(
            button(
                "work-list",
                match state.previous_page() {
                    Some(Page::Conversation { .. }) => "Back to conversation",
                    Some(Page::Work) | None => "Back to results",
                    Some(_) => "Back",
                },
            )
            .off(p.writing())
            .focusable(!p.writing())
            .on_press(|s: &mut State, tx: &mut Tx| s.close_work_detail(tx)),
        );
        if let Some(detail) = &p.detail {
            if !detail.ancestors.is_empty() {
                body = body.child(heading("Parent path"));
                let mut crumbs = row().gap(6.);
                for ancestor in &detail.ancestors {
                    let id = ancestor.id.clone();
                    crumbs = crumbs.child(
                        button(format!("work-ancestor-{id}"), &ancestor.title).on_press(
                            move |s: &mut State, tx: &mut Tx| {
                                let route = s.part_route(id.clone());
                                s.go(route, tx);
                            },
                        ),
                    );
                }
                body = body.child(el().w_full().scroll_x().child(crumbs));
            }
            body = body
                .child(
                    text(detail.task.title.clone())
                        .font(TextStyle::new(17., 650.))
                        .color(ink)
                        .wrap(),
                )
                .child(line("Status", detail.task.status_line()));
            let follow_busy = p.follow_pending.is_some();
            let follow_label = match p.followed {
                Some(true) => "Unfollow task",
                Some(false) => "Follow task",
                None if follow_busy => "Checking follow…",
                None => "Retry follow",
            };
            body = body.child(
                button("work-follow", follow_label)
                    .off(follow_busy)
                    .focusable(!follow_busy)
                    .on_press(State::follow_work),
            );
            if let Some(message) = p.follow_notice {
                body = body.child(muted(message).key("work-follow-notice"));
            }
            if let Some(message) = &detail.review_message_id {
                body = body.child(
                    crate::you::route_button(
                        "work-review",
                        "Open linked review",
                        &detail.thread_id,
                        message,
                    )
                    .off(p.writing()),
                );
            }
            body = body.child(requests::view(p, detail));
            let team_name = p
                .teams
                .iter()
                .find(|team| team.id == detail.task.team_id)
                .map(|team| team.name.as_str())
                .unwrap_or("Team name unavailable");
            // The sidebar has read every conversation's title.
            let titles = state.sidebar.as_ref().and_then(|s| s.data.threads());
            let thread_label = titles
                .as_ref()
                .and_then(|threads| threads.iter().find(|t| t.id == detail.thread_id))
                .map_or_else(|| detail.thread_label(), |t| t.title);
            body = body
                .child(line("Team", team_name))
                .child(line("Owner", detail.owner_label()))
                .child(line("Thread", thread_label));
            if let Some(source) = detail.workflow.clone()
                && let Ok(session) = &state.status
            {
                let session = session.clone();
                let task = detail.task.id.clone();
                let blocked = |panel: &Panel| {
                    panel.pending.is_some()
                        || panel.follow_pending.is_some()
                        || panel.writing()
                        || panel.planning.is_some()
                        || !panel.edit.text.is_empty()
                        || panel.edit.preedit().is_some()
                };
                body = body.child(
                    button("work-open-workflow", "Open originating workflow")
                        .off(blocked(p))
                        .focusable(!blocked(p))
                        .on_press(move |s: &mut State, tx: &mut Tx| {
                            let panel = &s.navigation.work;
                            if s.navigation.destination == Destination::Work
                                && s.navigation.same_session(&s.status)
                                && s.status.as_ref().ok() == Some(&session)
                                && !blocked(panel)
                                && panel.selected.as_ref() == Some(&task)
                                && panel.detail.as_ref().is_some_and(|d| {
                                    d.task.id == task && d.workflow.as_ref() == Some(&source)
                                })
                            {
                                let route = Page::Workflow {
                                    id: source.0.clone(),
                                };
                                if s.record(route.into()) {
                                    s.open_workflow_source(source.clone(), tx);
                                }
                            }
                        }),
                );
            }
            if let Ok(session) = &state.status {
                let session = session.clone();
                let thread = detail.thread_id.clone();
                body = body.child(
                    button("work-open-conversation", "Open conversation")
                        .off(p.pending.is_some() || p.writing())
                        .focusable(p.pending.is_none() && !p.writing())
                        .on_press(move |s: &mut State, tx: &mut Tx| {
                            if s.navigation.destination != Destination::Work
                                || !s.navigation.same_session(&s.status)
                                || s.status.as_ref().ok() != Some(&session)
                                || session.user.is_empty()
                            {
                                return;
                            }
                            let panel = &s.navigation.work;
                            if panel.pending.is_some()
                                || panel.writing()
                                || panel.planning.is_some()
                                || !panel.detail.as_ref().is_some_and(|d| d.thread_id == thread)
                            {
                                return;
                            }
                            s.go(Route::conversation(&thread), tx);
                            tx.clear_text_selection();
                            tx.focus("thread-back-task", false);
                        }),
                );
            }
            if detail.description_html
                && detail
                    .description
                    .as_deref()
                    .is_some_and(|s| !s.trim().is_empty())
                && let Ok(session) = &state.status
                && !session.user.is_empty()
            {
                let session = session.clone();
                let id = detail.task.id.clone();
                body = body.child(button("task-brief-preview", "Preview task brief").on_press(
                    move |s: &mut State, tx: &mut Tx| {
                        if s.status.as_ref().ok() == Some(&session) {
                            s.open_app(AppRef::Task(id.clone()), tx);
                        }
                    },
                ));
            } else {
                body = body.child(line(
                    "Description",
                    detail
                        .description
                        .as_deref()
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or("None"),
                ));
            }
            body = body.child(lifecycle::view(state, &detail.task));
            body = body.child(standards::view(p));
            if detail.task.state == TaskState::Done {
                body = body.child(line(
                    "Outcome",
                    detail.outcome.as_deref().unwrap_or("No outcome summary."),
                ));
            } else if let Some(notes) = &detail.notes {
                body = body.child(line("Notes", notes));
            }
            if let Some(refs) = crate::references::view(&p.references) {
                body = body.child(refs);
            }
            body = body.child(heading("Criteria"));
            if detail.done_when.is_empty() {
                body = body.child(muted("None"));
            } else {
                for criterion in &detail.done_when {
                    body = body.child(text(criterion.display()).color(ink).wrap());
                }
            }
            body = body.child(heading("Reasons"));
            if detail.reasons.is_empty() {
                body = body.child(muted("None"));
            } else {
                for reason in &detail.reasons {
                    body = body.child(text(reason.display()).color(ink).wrap());
                }
            }
            body = body.child(heading("Dependencies"));
            if detail.dependencies.is_empty() {
                body = body.child(muted("None"));
            } else {
                for dep_id in &detail.dependencies {
                    let id = dep_id.clone();
                    let label =
                        known_title(state, detail, dep_id).unwrap_or("Task title unavailable");
                    body = body.child(button(format!("work-dep-{id}"), label).on_press(
                        move |s: &mut State, tx: &mut Tx| {
                            s.go(Route::task(&id), tx);
                        },
                    ));
                }
            }
            let parts_heading = match detail.open_below.summary() {
                Some(open) => format!("Parts · {open}"),
                None => "Parts".into(),
            };
            body = body.child(heading(parts_heading));
            if detail.children.is_empty() {
                body = body.child(muted("None"));
            } else {
                body = append_parts(body, &detail.children, 0);
            }
        }
    }
    page.child(
        col()
            .grow(1.)
            .shrink()
            .w_full()
            .scroll(ScrollSpec::default())
            .child(body),
    )
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::{
        app::{Command, Session},
        local::Connection,
    };
    use rune::{Env, KeyEvent, Runtime};
    use std::{
        io::{Read, Write},
        net::TcpListener,
        path::PathBuf,
        sync::mpsc,
        thread,
    };

    pub(crate) fn state() -> (State, mpsc::Receiver<Command>) {
        let (commands, jobs) = mpsc::channel();
        (
            State {
                look: Default::default(),
                lost: false,
                navigation: Default::default(),
                messages: Default::default(),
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
            },
            jobs,
        )
    }

    #[test]
    fn task_open_marks_once_after_success_and_never_when_denied_or_replaced() {
        const TASK: &str = r#"{"ok":true,"data":{"task":{"id":"root","teamId":"team","ownerAgentId":null,"title":"Root","description":null,"doneWhen":[],"state":"accepted","dependencies":null,"threadId":"th","notes":null,"reasons":[],"paused":null,"need":null,"updatedAt":"2026-01-01T00:00:00Z"},"ancestors":[],"children":[],"openBelow":{"input":0,"review":0},"threadId":"th"}}"#;
        const DENIED: &str = r#"{"ok":false,"problems":[{"code":"not_found","message":"no"}]}"#;
        const USER: &str =
            r#"{"ok":true,"data":{"user":{"id":"u","teams":[{"id":"team","name":"Studio"}]}}}"#;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            for (action, status, body) in [
                ("open_task", "200 OK", TASK),
                ("open_user", "200 OK", USER),
                ("open_task", "200 OK", TASK),
                ("open_task", "422 Unprocessable Entity", DENIED),
            ] {
                let (mut stream, _) = listener.accept().unwrap();
                assert!(
                    read_http(&mut stream).starts_with(&format!("POST /api/actions/{action} "))
                );
                write_http(&mut stream, status, body);
            }
        });
        let client =
            Client::with_config(rune_http::ClientConfig::new().proxy(rune_http::ProxyConfig::None));
        let mut tx = Tx::default();
        let (mut s, jobs) = state();
        s.status.as_mut().unwrap().link.endpoint = crate::local::Endpoint::Local(port);

        assert!(s.go(crate::route::Route::task("replaced"), &mut tx));
        let Command::Screen(session, replaced) = jobs.try_recv().unwrap() else {
            panic!()
        };
        // The second success is a refresh whose reply lands before the next poll.
        for (opened, reload) in [(true, false), (true, true), (false, true)] {
            if reload {
                s.reload_work();
            } else {
                s.open_work_task("root".into(), &mut tx);
            }
            let Command::Screen(_, load) = jobs.try_recv().unwrap() else {
                panic!()
            };
            load(&client, &session, &|| true);
            assert!(s.poll_work(&mut tx));
            assert_eq!(s.navigation.work.opened_task().is_some(), opened);
            jobs.try_iter().count();
            for expected in [usize::from(opened), 0] {
                s.sync_opened_notifications(&tx);
                assert_eq!(jobs.try_iter().count(), expected);
            }
        }
        // Its request was dropped, so running it reaches neither the server nor the screen.
        replaced(&client, &session, &|| panic!("replaced open ran"));
        server.join().unwrap();
    }

    #[test]
    fn planning_requires_confirmation_and_never_resends_uncertain_write() {
        let (s, jobs) = state();
        let mut rt = Runtime::new(s, crate::view, (720., 580.), Env::new(false, 2.));
        let parent = TaskDetail::parse(
            &json(r#"{"task":{"id":"top","teamId":"team","ownerAgentId":null,"title":"Top","doneWhen":[],"state":"accepted","threadId":"th","reasons":[]},"ancestors":[],"children":[],"openBelow":{"input":0,"review":0},"threadId":"th"}"#).unwrap(),
            "top",
        )
        .unwrap();
        rt.update(|s, tx| s.go_new(Route::task("top"), tx));
        let _ = jobs.try_recv().unwrap();
        rt.update(|s, _| {
            let work = &mut s.navigation.work;
            (work.pending, work.detail) = (None, Some(parent));
            s.plan_task(true);
        });
        rt.frame(1. / 60.);
        assert!(
            rt.elements()
                .iter()
                .any(|e| e.key.as_deref() == Some("plan-title"))
        );
        rt.update(|s, _| {
            s.navigation.work.planning.as_mut().unwrap().title = TextEdit::new("New plan");
            s.save_plan();
        });
        rt.frame(1. / 60.);
        assert!(
            rt.elements()
                .iter()
                .any(|e| e.key.as_deref() == Some("plan-confirm"))
        );
        assert!(jobs.try_recv().is_err());
        rt.update(|s, _| {
            s.save_plan();
            s.save_plan();
        });
        let Command::Screen(session, job) = jobs.try_recv().unwrap() else {
            panic!()
        };
        assert!(jobs.try_recv().is_err());
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut session = session;
        session.link.endpoint =
            crate::local::Endpoint::Local(listener.local_addr().unwrap().port());
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let request = read_http(&mut stream);
            assert!(request.starts_with("POST /api/actions/edit_task "));
            let body = json(request.split("\r\n\r\n").nth(1).unwrap()).unwrap();
            assert_eq!(string(&body, "title"), Some("New plan"));
            assert_eq!(string(&body, "teamId"), Some("team"));
            assert!(body.get("startRun").is_none());
            // Connection ends without a response: outcome is unknown.
        });
        let client =
            Client::with_config(rune_http::ClientConfig::new().proxy(rune_http::ProxyConfig::None));
        job(&client, &session, &|| true);
        server.join().unwrap();
        rt.update(|s, tx| {
            assert!(s.poll_work(tx));
            s.save_plan();
        });
        rt.frame(1. / 60.);
        assert!(
            rt.elements()
                .iter()
                .any(|e| e.key.as_deref() == Some("plan-reload"))
        );
        // Escape and reloading cannot discard an uncertain write guard.
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(1. / 60.);
        assert!(rt.state.navigation.work.planning.is_some());
        assert!(jobs.try_recv().is_err());

        // Move UI excludes descendants and killed tasks; 422 refusal unlocks draft.
        let row = |id, state| {
            format!(
                r#"{{"id":"{id}","teamId":"team","title":"{id}","state":"{state}","updatedAt":"2026-01-01T00:00:00Z"}}"#
            )
        };
        let tasks = format!(
            r#"{{"ok":true,"data":[{},{},{}]}}"#,
            row("child", "accepted"),
            row("dead", "killed"),
            row("other", "accepted")
        );
        let server = crate::sidebar_data::tests::answering(std::collections::HashMap::from([(
            "search_tasks",
            tasks,
        )]));
        rt.update(|s, _| {
            let session = Session {
                link: server,
                user: "u".into(),
            };
            let wake = std::sync::Arc::new(|| {});
            s.sidebar = Some(crate::sidebar::Sidebar::new(&session, &s.profile, wake));
        });
        for _ in 0..500 {
            let mut read = false;
            rt.update(|s, _| {
                let data = &mut s.sidebar.as_mut().unwrap().data;
                data.poll();
                read = data.tasks().is_some();
            });
            if read {
                break;
            }
            thread::sleep(std::time::Duration::from_millis(10));
        }
        let detail = TaskDetail::parse(
            &json(r#"{"task":{"id":"root","teamId":"team","ownerAgentId":null,"title":"Root","description":"<b>app</b>","descriptionFormat":"html","doneWhen":[],"state":"accepted","dependencies":null,"threadId":"th","notes":null,"reasons":[],"paused":null,"need":null,"updatedAt":"2026-01-01T00:00:00Z"},"ancestors":[],"children":[{"id":"child","teamId":"team","ownerAgentId":null,"title":"Child","state":"accepted","paused":null,"need":null,"children":[],"openBelow":{"input":0,"review":0}}],"openBelow":{"input":0,"review":0},"threadId":"th"}"#).unwrap(),
            "root",
        ).unwrap();
        rt.update(|s, _| {
            s.navigation.work.planning = None;
            s.navigation.work.selected = Some("root".into());
            s.navigation.work.detail = Some(detail);
        });
        rt.frame(1. / 60.);
        assert!(
            rt.elements()
                .iter()
                .any(|e| e.key.as_deref() == Some("task-brief-preview") && !e.exiting)
        );
        assert!(
            !rt.elements()
                .iter()
                .any(|e| e.text.as_deref().is_some_and(|t| t.contains("<b>app</b>")))
        );
        rt.update(|s, _| {
            s.plan_task(false);
        });
        rt.frame(1. / 60.);
        let has =
            |rt: &Runtime<State>, k| rt.elements().iter().any(|e| e.key.as_deref() == Some(k));
        assert!(
            !has(&rt, "plan-parent-child")
                && has(&rt, "plan-parent-other")
                && !has(&rt, "plan-dep-dead")
                && !has(&rt, "plan-detach")
        );

        assert!(has(&rt, "plan-brief"));
        // Definitive 422 rejection unlocks draft instead of locking on plan-reload.
        rt.update(|s, _| {
            s.save_plan();
            s.save_plan();
        });
        let Command::Screen(mut session, job) = jobs.try_recv().unwrap() else {
            panic!()
        };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        session.link.endpoint =
            crate::local::Endpoint::Local(listener.local_addr().unwrap().port());
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let req = read_http(&mut stream);
            let body = json(req.split("\r\n\r\n").nth(1).unwrap()).unwrap();
            assert_eq!(string(&body, "version"), Some("2026-01-01T00:00:00Z"));
            assert!(body.get("description").is_none() && body.get("dependencies").is_none());
            write_http(
                &mut stream,
                "422 Unprocessable Entity",
                r#"{"ok":false,"problems":[{"code":"cycle","message":"cycle"}]}"#,
            );
        });
        job(&client, &session, &|| true);
        server.join().unwrap();
        rt.update(|s, tx| assert!(s.poll_work(tx)));
        rt.frame(1. / 60.);
        assert!(has(&rt, "plan-review"));
    }

    pub(crate) fn focused_key(rt: &Runtime<State>) -> Option<String> {
        rt.elements()
            .into_iter()
            .find(|el| el.focused && !el.exiting)
            .and_then(|el| el.key)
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

    fn listed(id: &str, title: &str, position: u32) -> String {
        format!(
            r#"{{"id":"{id}","teamId":"team","title":"{title}","state":"accepted","position":{position}}}"#
        )
    }
    fn opened(title: &str, paused: &str, attachments: &str) -> String {
        format!(
            r#"{{"task":{{"id":"a","teamId":"team","ownerAgentId":"owner","title":"{title}","doneWhen":[],"state":"accepted","threadId":"th","reasons":[],"paused":{paused},"updatedAt":"{title}"}},"ancestors":[],"children":[],"openBelow":{{"input":0,"review":0}},"attachments":{attachments}}}"#
        )
    }
    fn live() -> navigation::refresh_tests::Live {
        let mut live = navigation::refresh_tests::Live::new();
        live.answer(
            "open_user",
            r#"{"user":{"id":"u","teams":[{"id":"team","name":"Studio"}]},"follows":[]}"#,
        );
        live.answer(
            "search_tasks",
            &format!("[{},{}]", listed("a", "A", 1), listed("b", "B", 2)),
        );
        live.answer("open_task", &opened("A", "null", "[]"));
        live.answer("search_users", r#"[{"id":"owner","name":"Ada"}]"#);
        live.rt.update(|s, tx| s.go_new(Route::task("a"), tx));
        live.settle();
        assert!(live.shows("Status: Accepted"), "{:?}", live.shown());
        live
    }
    fn due(live: &mut navigation::refresh_tests::Live) {
        live.rt.update(|s, _| s.navigation.work.again.ask());
        live.poll();
    }

    #[test]
    fn an_open_screen_with_nothing_changing_asks_for_nothing() {
        let mut live = live();
        live.asked();
        for _ in 0..200 {
            live.poll();
        }
        assert_eq!(live.work(), 0);
        assert!(live.asked().is_empty());
    }

    #[test]
    fn open_task_refreshes_quietly_and_keeps_draft_owner_and_open_document() {
        let mut live = live();
        live.answer("search_documents", r#"[{"id":"d1","title":"Plan"}]"#);
        live.answer("open_document", r#"{"document":{"id":"d1","title":"Plan","body":"Body","format":"markdown","version":1,"updatedBy":"owner","scopeKind":"factory","scopeId":null},"ancestors":[],"children":[]}"#);
        live.answer("open_task", &opened("A", "null", r#"["d1"]"#));
        due(&mut live);
        live.settle();
        assert!(live.shows("Owner: Ada"), "{:?}", live.shown());
        live.rt
            .update(|s, _| s.navigation.work.edit = TextEdit::new("My draft"));
        live.focus("work-edit");

        live.answer("open_task", &opened("A2", "null", r#"["d1"]"#));
        live.fail("search_users");
        due(&mut live);
        assert_eq!(live.work(), 1);
        assert!(live.poll());
        assert!(live.shows("A2") && !live.shows("Loading task…"));
        assert!(live.shows("Owner: Ada"), "{:?}", live.shown());
        assert_eq!(live.focused().as_deref(), Some("work-edit"));
        assert_eq!(live.rt.state.navigation.work.edit.text, "My draft");

        // A document being read stays open when the task's documents change.
        live.answer("search_users", r#"[{"id":"owner","name":"Ada"}]"#);
        live.click("reference-d1");
        live.settle();
        assert!(live.shows("Body"), "{:?}", live.shown());
        live.answer(
            "search_documents",
            r#"[{"id":"d1","title":"Plan"},{"id":"d2","title":"Notes"}]"#,
        );
        live.answer("open_task", &opened("A3", "null", r#"["d1","d2"]"#));
        due(&mut live);
        live.settle();
        assert!(live.shows("A3") && live.shows("Body"), "{:?}", live.shown());
        assert_eq!(live.focused().as_deref(), Some("reference-back"));
        // Nor does the list reload under a focused document button.
        live.click("reference-back");
        live.focus("reference-d1");
        due(&mut live);
        live.settle();
        assert_eq!(live.focused().as_deref(), Some("reference-d1"));
        live.focus("work-edit");
        due(&mut live);
        live.settle();
        assert!(live.rt.find("reference-d2").is_some());

        // Leaving the task drops its refresh.
        due(&mut live);
        live.asked();
        live.click("work-list");
        live.work();
        assert!(live.asked().is_empty());
    }

    #[test]
    fn a_refresh_read_before_a_change_never_replaces_its_result() {
        let mut live = live();
        live.settle();
        due(&mut live);
        live.asked();
        // Both answers arrive before the next poll.
        live.answer("edit_task", &opened("A", r#""hold""#, "[]"));
        live.click("lifecycle-pause");
        live.work();
        assert_eq!(
            live.asked(),
            ["open_task", "search_users", "edit_task", "search_users"]
        );
        live.poll();
        assert!(
            live.rt.find("lifecycle-resume").is_some(),
            "{:?}",
            live.shown()
        );

        // Nothing is refreshed while a change is being saved.
        live.answer("open_task", &opened("A", r#""hold""#, "[]"));
        live.click("lifecycle-resume");
        due(&mut live);
        assert!(!live.rt.state.navigation.work.again.in_flight());
        live.answer("edit_task", &opened("A", "null", "[]"));
        // The read the first save put off is put off again, and never sent.
        assert_eq!(live.work(), 2);
        live.poll();
        assert!(live.rt.find("lifecycle-pause").is_some());
    }

    #[test]
    fn read_owner_learns_active_run_from_search_users() {
        let mut live = live();
        live.answer(
            "search_users",
            r#"[{"id":"owner","name":"Claude for Finn","run":true,"status":"active"}]"#,
        );
        due(&mut live);
        live.settle();
        let detail = live.rt.state.navigation.work.detail.as_ref().unwrap();
        assert_eq!(detail.owner_name.as_deref(), Some("Claude for Finn"));
        assert!(detail.active_run_owner);
        for user in [
            r#"[{"id":"owner","name":"Claude for Finn","run":true,"status":"retired"}]"#,
            r#"[{"id":"owner","name":"Ada","run":false,"status":"active"}]"#,
        ] {
            live.answer("search_users", user);
            due(&mut live);
            live.settle();
            let detail = live.rt.state.navigation.work.detail.as_ref().unwrap();
            assert!(!detail.active_run_owner, "{user}");
        }
    }

    #[test]
    fn a_task_that_did_not_load_can_be_retried_and_belongs_to_one_person() {
        let (s, jobs) = state();
        let mut rt = Runtime::new(s, crate::view, (720., 580.), Env::new(false, 2.));
        let has = |rt: &Runtime<State>, key: &str| {
            let mut elements = rt.elements().into_iter();
            elements.any(|e| !e.exiting && e.key.as_deref() == Some(key))
        };
        rt.update(|s, tx| s.go_new(Route::task("t1"), tx));
        let Command::Screen(session, job) = jobs.try_recv().unwrap() else {
            panic!()
        };
        job(&Client::new(), &session, &|| false);
        rt.update(|s, tx| assert!(s.poll_screen(tx)));
        rt.frame(1. / 60.);
        assert!(has(&rt, "work-retry"));
        rt.update(|s, _| s.reload_work());
        rt.frame(1. / 60.);
        assert!(!has(&rt, "work-retry") && jobs.try_recv().is_ok());

        // Identity change resets the task screen via poll_screen.
        rt.state.status.as_mut().unwrap().user = "other".into();
        rt.update(|s, tx| assert!(s.poll_screen(tx)));
        assert_eq!(rt.state.navigation.destination, Destination::Home);
    }

    #[test]
    fn ime_preedit_blocks_escape_on_task_and_planning() {
        let (s, jobs) = state();
        let mut rt = Runtime::new(s, crate::view, (720., 700.), Env::new(false, 2.));
        let raw = json(r#"{"task":{"id":"t1","teamId":"team-1","ownerAgentId":null,"title":"Ship","description":null,"descriptionFormat":"markdown","doneWhen":[],"state":"accepted","dependencies":null,"threadId":"th-1","notes":null,"reasons":[],"paused":null,"need":null,"updatedAt":"v1"},"ancestors":[],"children":[],"openBelow":{"input":0,"review":0},"threadId":"th-1"}"#).unwrap();
        let detail = TaskDetail::parse(&raw, "t1").unwrap();
        rt.update(|s, tx| {
            s.go(Route::task("t1"), tx);
            let _ = jobs.try_recv();
            s.navigation.work.pending = None;
            s.navigation.work.detail = Some(detail);
        });
        rt.frame(1. / 60.);

        // IME preedit in planning blocks Escape and save_plan; commit lets Escape close planning.
        rt.update(|s, _| s.plan_task(false));
        rt.frame(1. / 60.);
        rt.update(|_, tx| tx.focus("plan-title", false));
        rt.frame(1. / 60.);
        rt.ime(rune::Ime::Preedit("い".into(), Some((0, 3)), Vec::new()));
        rt.frame(1. / 60.);
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.update(|s, _| s.save_plan());
        rt.frame(1. / 60.);
        assert!(rt.state.navigation.work.planning.is_some());
        rt.ime(rune::Ime::Commit("い".into()));
        rt.frame(1. / 60.);
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(1. / 60.);
        assert!(rt.state.navigation.work.planning.is_none());

        // IME preedit in work-edit blocks Escape from leaving the task; commit lets Escape leave.
        rt.update(|_, tx| tx.focus("work-edit", false));
        rt.frame(1. / 60.);
        rt.ime(rune::Ime::Preedit("あ".into(), Some((0, 3)), Vec::new()));
        rt.frame(1. / 60.);
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(1. / 60.);
        assert_eq!(rt.state.navigation.destination, Destination::Work);
        rt.ime(rune::Ime::Commit("あ".into()));
        rt.frame(1. / 60.);
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(1. / 60.);
        assert_eq!(rt.state.navigation.destination, Destination::Home);
    }

    #[test]
    fn authenticated_task_detail_criteria_parts_reasons_and_dependencies() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let u1 = r#"[{"id":"a492","name":"Ada","run":true}]"#;
            let tfb = r#"{"task":{"id":"t-fb","teamId":"tm9","ownerAgentId":"u9","title":"F","description":"Kept","doneWhen":[],"state":"accepted","threadId":"th9","reasons":[]},"ancestors":[],"children":[],"openBelow":{"input":0,"review":0},"threadId":"th9","attachments":[]}"#;
            let topen = r#"{"task":{"id":"t-open","teamId":"team-1","ownerAgentId":null,"title":"O","doneWhen":[],"state":"proposed","threadId":"th9","reasons":[]},"ancestors":[],"children":[],"openBelow":{"input":0,"review":0},"threadId":"th9","attachments":[]}"#;
            for (path, expect_text, body) in [
                (
                    "open_task",
                    false,
                    r#"{
                        "task":{
                            "id":"f2deda0d",
                            "parentTaskId":null,
                            "teamId":"team-1",
                            "ownerAgentId":"a492",
                            "title":"Draft the trial reminder email",
                            "description":"Keep it short",
                            "descriptionFormat":"markdown",
                            "doneWhen":[{"id":"billing","what":"Names the billing day","by":"review","state":"open","how":null}],
                            "state":"accepted",
                            "dependencies":"[\"dep-1\",\"dep-2\"]",
                            "threadId":"fa8e",
                            "notes":"Check legal",
                            "reasons":[
                                {"id":"r1","kind":"decision","what":"Send 3 days before","state":"made","why":"Matches billing cadence"},
                                {"id":"r2","kind":"assumption","what":"Dates are final","state":"open","why":null}
                            ],
                            "paused":"hold",
                            "need":"input"
                        },
                        "ancestors":[{"id":"root-0","teamId":"team-1","ownerAgentId":null,"title":"Launch campaign","state":"in_progress","paused":null,"need":null}],
                        "children":[
                            {
                                "id":"part-1",
                                "parentTaskId":"f2deda0d",
                                "teamId":"team-1",
                                "ownerAgentId":null,
                                "title":"Confirm the trial dates",
                                "state":"proposed",
                                "paused":null,
                                "need":null,
                                "children":[
                                    {
                                        "id":"grand-1",
                                        "parentTaskId":"part-1",
                                        "teamId":"team-1",
                                        "ownerAgentId":null,
                                        "title":"Verify invoice schedule",
                                        "state":"blocked",
                                        "paused":null,
                                        "need":"review",
                                        "children":[],
                                        "openBelow":{"input":0,"review":0}
                                    }
                                ],
                                "openBelow":{"input":0,"review":1}
                            }
                        ],
                        "openBelow":{"input":0,"review":1},
                        "threadId":"fa8e",
                        "attachments":["doc-1"]
                    }"#,
                ),
                ("search_users", false, u1),
                (
                    "open_user",
                    false,
                    r#"{"user":{"id":"u","teams":[{"id":"team-1","name":"Harbor Studio"},{"id":"team-2","name":"Ops"}]}}"#,
                ),
                ("open_task", false, tfb),
                ("search_users", true, ""),
                ("open_task", false, topen),
            ] {
                let (mut stream, _) = listener.accept().unwrap();
                let req = read_http(&mut stream);
                assert!(req.starts_with(&format!("POST /api/actions/{path} ")));
                assert!(req.to_lowercase().contains("x-api-key: secret"));
                if path == "search_users" {
                    let id = if expect_text { "u9" } else { "a492" };
                    assert!(
                        req.ends_with(&format!(r#"{{"ids":["{id}"],"limit":1}}"#)),
                        "{req}"
                    );
                }
                let (st, env) = if path == "search_users" && expect_text {
                    ("500 Err", "err".into())
                } else {
                    ("200 OK", format!(r#"{{"ok":true,"data":{body}}}"#))
                };
                write_http(&mut stream, st, &env);
            }
        });

        let (mut s, jobs) = state();
        s.status.as_mut().unwrap().link.endpoint = crate::local::Endpoint::Local(port);
        let session = s.status.clone().unwrap();
        let client =
            Client::with_config(rune_http::ClientConfig::new().proxy(rune_http::ProxyConfig::None));

        let Output::Detail(detail, teams) = Load {
            id: "f2deda0d".into(),
            need_teams: true,
        }
        .run(&client, &session)
        .unwrap() else {
            panic!()
        };
        assert_eq!(detail.task.owner_id.as_deref(), Some("a492"));
        assert_eq!(detail.owner_label(), "Ada");
        assert_eq!(detail.thread_label(), "Thread title unavailable");
        assert_eq!(detail.task.need, Some(Need::Input));
        assert_eq!(detail.task.paused, Some(Paused::Hold));
        assert_eq!(detail.done_when.len(), 1);
        assert_eq!(
            detail.done_when[0].display(),
            "[Open] Names the billing day · Review"
        );
        assert_eq!(detail.reasons.len(), 2);
        assert_eq!(
            detail.reasons[0].display(),
            "Decision (made): Send 3 days before — Matches billing cadence"
        );
        assert_eq!(
            detail.reasons[1].display(),
            "Assumption (open): Dates are final"
        );
        assert_eq!(detail.dependencies, vec!["dep-1", "dep-2"]);
        assert_eq!(detail.ancestors.len(), 1);
        assert_eq!(detail.children.len(), 1);
        assert_eq!(detail.children[0].children.len(), 1);
        assert_eq!(detail.children[0].children[0].task.id, "grand-1");
        assert_eq!(detail.open_below.review, 1);
        assert_eq!(detail.attachments, vec!["doc-1"]);
        let open = |id: &str| {
            let r = Load {
                id: id.into(),
                need_teams: false,
            };
            match r.run(&client, &session).unwrap() {
                Output::Detail(d, _) => d,
                _ => panic!(),
            }
        };
        let (fb, unassigned) = (open("t-fb"), open("t-open"));
        assert_eq!(fb.description.as_deref(), Some("Kept"));
        server.join().unwrap();

        let mut rt = Runtime::new(s, crate::view, (720., 720.), Env::new(false, 2.));
        let titles = crate::sidebar_data::tests::answering(std::collections::HashMap::from([
            (
                "search_threads",
                r#"{"ok":true,"data":[{"id":"fa8e","computedTitle":"Release","lastActiveAt":"2026-01-01T00:00:00Z"}]}"#.into(),
            ),
            (
                "search_tasks",
                r#"{"ok":true,"data":[{"id":"dep-1","teamId":"team-1","title":"Prep","state":"done","updatedAt":"2026-01-01T00:00:00Z"}]}"#.into(),
            ),
        ]));
        rt.update(|s, tx| {
            s.go_new(crate::route::Route::task("t1"), tx);
            let _ = jobs.try_recv();
            s.navigation.work.teams = teams;
            let session = crate::app::Session {
                link: titles.clone(),
                user: "u".into(),
            };
            s.sidebar = Some(crate::sidebar::Sidebar::new(
                &session,
                &s.profile,
                std::sync::Arc::new(|| {}),
            ));
        });
        for _ in 0..500 {
            let mut read = false;
            rt.update(|s, _| {
                let data = &mut s.sidebar.as_mut().unwrap().data;
                data.poll();
                read = data.threads().is_some() && data.tasks().is_some();
            });
            if read {
                break;
            }
            thread::sleep(std::time::Duration::from_millis(10));
        }
        let show = |rt: &mut Runtime<State>, d: TaskDetail, wants: &[&str], bans: &[&str]| {
            rt.update(|s, _| {
                let w = &mut s.navigation.work;
                (w.pending, w.selected, w.detail) = (None, Some(d.task.id.clone()), Some(d));
            });
            rt.frame(1. / 60.);
            let t: Vec<_> = rt.elements().into_iter().filter_map(|e| e.text).collect();
            assert!(wants.iter().all(|w| t.iter().any(|x| x == w)), "{t:?}");
            assert!(
                !t.iter().any(|x| bans.iter().any(|b| x.contains(b))),
                "{t:?}"
            );
        };
        let w1 = ["Team: Harbor Studio", "Owner: Ada", "Thread: Release"];
        show(
            &mut rt,
            detail,
            &w1,
            &["a492", "fa8e", "doc-1", "dep-1", "dep-2"],
        );
        let els = rt.elements();
        let lbl = |k| {
            els.iter()
                .find(|e| e.key.as_deref() == Some(k))?
                .label
                .as_deref()
        };
        assert_eq!(
            (lbl("work-dep-dep-1"), lbl("work-dep-dep-2")),
            (Some("Prep"), Some("Task title unavailable"))
        );
        rt.update(|_, tx| tx.focus("work-dep-dep-2", false));
        rt.frame(1. / 60.);
        let sp = KeyEvent {
            key: Key::Text(" ".into()),
            mods: Mods::default(),
        };
        (rt.key(sp.clone()), rt.key_up(sp), rt.frame(1. / 60.));
        assert!(
            rt.state.navigation.work.selected.as_deref() == Some("dep-2")
                && jobs.try_recv().is_ok()
        );
        let ft = "Team: Team name unavailable";
        let fo = "Owner: Owner name unavailable";
        let fth = "Thread: Thread title unavailable";
        show(&mut rt, fb, &[ft, fo, fth], &["tm9", "u9", "th9"]);
        show(&mut rt, unassigned, &["Owner: Unassigned"], &[]);
    }

    #[test]
    fn a_revoked_person_keeps_nothing_of_the_task() {
        let (s, jobs) = state();
        let mut rt = Runtime::new(s, crate::view, (720., 580.), Env::new(false, 2.));
        rt.update(|s, tx| s.go_new(Route::task("t1"), tx));
        let Command::Screen(session, job) = jobs.try_recv().unwrap() else {
            panic!()
        };
        rt.update(|s, _| {
            s.navigation.work.teams = vec![Team {
                id: "team-1".into(),
                name: "Studio".into(),
            }];
        });
        let (port, server) = crate::transport::serve(vec![Some((403, "{}"))]);
        let mut revoked = session.clone();
        revoked.link.endpoint = crate::local::Endpoint::Local(port);
        job(&Client::new(), &revoked, &|| true);
        server.join().unwrap();
        rt.update(|s, tx| assert!(s.poll_screen(tx)));
        rt.frame(1. / 60.);
        let work = &rt.state.navigation.work;
        assert!(work.teams.is_empty() && work.selected.is_none());
        assert_eq!(work.notice, Some(ACCESS_DENIED));
        assert_eq!(focused_key(&rt).as_deref(), Some("work-back"));
    }

    fn has_live(rt: &Runtime<State>, key: &str) -> bool {
        rt.elements()
            .into_iter()
            .any(|e| !e.exiting && e.key.as_deref() == Some(key))
    }

    #[test]
    fn rejects_invalid_reason_state_and_malformed_dependencies() {
        let bad_reason = json(
            r#"{
                "task":{
                    "id":"a","teamId":"t","ownerAgentId":null,"title":"T","description":null,
                    "descriptionFormat":"markdown","doneWhen":[],"state":"accepted",
                    "dependencies":null,"threadId":"th","notes":null,
                    "reasons":[{"id":"r1","kind":"decision","what":"X","state":"held","why":null}],
                    "paused":null,"need":null
                },
                "ancestors":[],"children":[],"openBelow":{"input":0,"review":0},"threadId":"th"
            }"#,
        )
        .unwrap();
        assert!(TaskDetail::parse(&bad_reason, "a").is_none());

        let bad_deps = json(
            r#"{
                "task":{
                    "id":"a","teamId":"t","ownerAgentId":null,"title":"T","description":null,
                    "descriptionFormat":"markdown","doneWhen":[],"state":"accepted",
                    "dependencies":"not-json","threadId":"th","notes":null,"reasons":[],
                    "paused":null,"need":null
                },
                "ancestors":[],"children":[],"openBelow":{"input":0,"review":0},"threadId":"th"
            }"#,
        )
        .unwrap();
        assert!(TaskDetail::parse(&bad_deps, "a").is_none());

        let html_desc = json(
            r#"{
                "task":{
                    "id":"a","teamId":"t","ownerAgentId":null,"title":"T",
                    "description":"<html><script>alert(1)</script></html>",
                    "descriptionFormat":"html","doneWhen":[],"state":"accepted",
                    "dependencies":"[]","threadId":"th","notes":null,"reasons":[],
                    "paused":null,"need":null
                },
                "ancestors":[],"children":[],"openBelow":{"input":0,"review":0},"threadId":"th"
            }"#,
        )
        .unwrap();
        let parsed = TaskDetail::parse(&html_desc, "a").unwrap();
        assert!(parsed.description_html);
        assert!(parsed.dependencies.is_empty());
        let blank_rev = json(r#"{"task":{"id":"a","teamId":"t","ownerAgentId":null,"title":"T","description":null,"descriptionFormat":"markdown","doneWhen":[],"state":"review","dependencies":null,"threadId":"th","reviewMessageId":"  ","notes":null,"reasons":[],"paused":null,"need":null},"ancestors":[],"children":[],"openBelow":{"input":0,"review":0},"threadId":"th"}"#).unwrap();
        assert!(TaskDetail::parse(&blank_rev, "a").is_none());
    }

    #[test]
    fn whitespace_only_html_description_renders_none() {
        let (s, jobs) = state();
        let mut rt = Runtime::new(s, crate::view, (720., 580.), Env::new(false, 2.));
        let raw = json(r#"{"task":{"id":"t1","teamId":"team-1","ownerAgentId":null,"title":"Blank HTML","description":"   ","descriptionFormat":"html","doneWhen":[],"state":"accepted","dependencies":null,"threadId":"th-1","notes":null,"reasons":[],"paused":null,"need":null,"updatedAt":"v1"},"ancestors":[],"children":[],"openBelow":{"input":0,"review":0},"threadId":"th-1"}"#).unwrap();
        let detail = TaskDetail::parse(&raw, "t1").unwrap();
        assert_eq!(detail.description.as_deref(), Some("   "));
        rt.update(|s, tx| {
            s.go_new(crate::route::Route::task("t1"), tx);
            let _ = jobs.try_recv();
            s.navigation.work.pending = None;
            s.navigation.work.selected = Some("t1".into());
            s.navigation.work.detail = Some(detail);
        });
        rt.frame(1. / 60.);
        let texts: Vec<_> = rt.elements().into_iter().filter_map(|e| e.text).collect();
        assert!(
            texts.iter().any(|t| t == "Description: None"),
            "expected Description: None, got {texts:?}"
        );
        assert!(!has_live(&rt, "task-brief-preview"));
    }

    #[test]
    fn html_brief_wire_preserves_raw_source_blocks_stale_update_and_keeps_title_only_edits() {
        let raw_v1 = "  <section>\n  <b>Old</b>\n</section>  ";
        let raw_v2 = "  <main>\n  <b>New</b>\n</main>  ";
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let raw_v1_json = Value::from(raw_v1).to_string();
        let raw_v2_json = Value::from(raw_v2).to_string();
        let server = thread::spawn(move || {
            let task_v1 = format!(
                r#"{{"ok":true,"data":{{"task":{{"id":"t1","teamId":"team-1","ownerAgentId":null,"title":"Brief","description":{raw_v1_json},"descriptionFormat":"html","doneWhen":[],"state":"accepted","dependencies":null,"threadId":"th-1","notes":null,"reasons":[],"paused":null,"need":null,"updatedAt":"v1"}},"ancestors":[],"children":[],"openBelow":{{"input":0,"review":0}},"threadId":"th-1"}}}}"#
            );
            let task_v2 = format!(
                r#"{{"ok":true,"data":{{"task":{{"id":"t1","teamId":"team-1","ownerAgentId":null,"title":"Brief","description":{raw_v2_json},"descriptionFormat":"html","doneWhen":[],"state":"accepted","dependencies":null,"threadId":"th-1","notes":null,"reasons":[],"paused":null,"need":null,"updatedAt":"v2"}},"ancestors":[],"children":[],"openBelow":{{"input":0,"review":0}},"threadId":"th-1"}}}}"#
            );
            // 1. open_task returns raw HTML with whitespace and newlines, then teams load once.
            let (mut stream, _) = listener.accept().unwrap();
            let req = read_http(&mut stream);
            assert!(req.starts_with("POST /api/actions/open_task "));
            write_http(&mut stream, "200 OK", &task_v1);
            let (mut stream, _) = listener.accept().unwrap();
            let req = read_http(&mut stream);
            assert!(req.starts_with("POST /api/actions/open_user "));
            write_http(
                &mut stream,
                "200 OK",
                r#"{"ok":true,"data":{"user":{"id":"u","teams":[{"id":"team-1","name":"Studio"}]}}}"#,
            );

            // 2. Title-only edit preserves HTML (omits description & descriptionFormat) and sends version.
            let (mut stream, _) = listener.accept().unwrap();
            let req = read_http(&mut stream);
            assert!(req.starts_with("POST /api/actions/edit_task "));
            let body = json(req.split("\r\n\r\n").nth(1).unwrap()).unwrap();
            assert_eq!(string(&body, "title"), Some("Renamed"));
            assert_eq!(string(&body, "version"), Some("v1"));
            assert!(body.get("description").is_none());
            assert!(body.get("descriptionFormat").is_none());
            write_http(&mut stream, "200 OK", &task_v1);

            // 3. Edited HTML brief sends exact raw HTML, format=html, version=v1; server replies 422 stale.
            let (mut stream, _) = listener.accept().unwrap();
            let req = read_http(&mut stream);
            assert!(req.starts_with("POST /api/actions/edit_task "));
            let body = json(req.split("\r\n\r\n").nth(1).unwrap()).unwrap();
            assert_eq!(string(&body, "description"), Some(raw_v2));
            assert_eq!(string(&body, "descriptionFormat"), Some("html"));
            assert_eq!(string(&body, "version"), Some("v1"));
            write_http(
                &mut stream,
                "422 Unprocessable Entity",
                r#"{"ok":false,"problems":[{"code":"stale","message":"changed"}]}"#,
            );

            // 4. Reload after stale and save with fresh version succeeds.
            let (mut stream, _) = listener.accept().unwrap();
            let req = read_http(&mut stream);
            assert!(req.starts_with("POST /api/actions/open_task "));
            write_http(&mut stream, "200 OK", &task_v2);

            let (mut stream, _) = listener.accept().unwrap();
            let req = read_http(&mut stream);
            assert!(req.starts_with("POST /api/actions/edit_task "));
            let body = json(req.split("\r\n\r\n").nth(1).unwrap()).unwrap();
            assert_eq!(string(&body, "description"), Some(raw_v1));
            assert_eq!(string(&body, "descriptionFormat"), Some("html"));
            assert_eq!(string(&body, "version"), Some("v2"));
            write_http(&mut stream, "200 OK", &task_v1);
        });

        let (mut s, jobs) = state();
        s.status.as_mut().unwrap().link.endpoint = crate::local::Endpoint::Local(port);
        let client =
            Client::with_config(rune_http::ClientConfig::new().proxy(rune_http::ProxyConfig::None));
        let mut rt = Runtime::new(s, crate::view, (720., 700.), Env::new(false, 2.));
        let step = |rt: &mut Runtime<State>| {
            let Command::Screen(sess, job) = jobs.try_recv().unwrap() else {
                panic!()
            };
            job(&client, &sess, &|| true);
            rt.update(|s, tx| assert!(s.poll_work(tx)));
            rt.frame(1. / 60.);
        };

        rt.update(|s, tx| {
            s.go_new(crate::route::Route::task("t1"), tx);
            let _ = jobs.try_recv();
            s.navigation.work.pending = None;
            s.open_work_task("t1".into(), tx);
        });
        step(&mut rt);
        let _ = jobs.try_recv(); // follow lookup
        assert_eq!(
            rt.state
                .navigation
                .work
                .detail
                .as_ref()
                .and_then(|d| d.description.as_deref()),
            Some(raw_v1)
        );

        // Title-only edit omits description/descriptionFormat.
        rt.update(|s, _| {
            s.plan_task(false);
            s.navigation.work.planning.as_mut().unwrap().title = TextEdit::new("Renamed");
            s.save_plan();
            s.save_plan();
        });
        step(&mut rt);

        // HTML brief edit hits 422 stale -> locked on plan-reload, no retry or silent lost update.
        rt.update(|s, _| {
            s.navigation.work.planning = None;
            s.plan_task(false);
        });
        rt.frame(1. / 60.);
        rt.update(|_, tx| tx.focus("plan-brief", false));
        rt.frame(1. / 60.);
        rt.update(|s, _| {
            let d = s.navigation.work.planning.as_mut().unwrap();
            d.title = TextEdit::new("Brief");
            d.brief = TextEdit::new(raw_v2);
            s.save_plan();
        });
        rt.frame(1. / 60.);
        assert!(
            rt.elements()
                .iter()
                .any(|e| e.text.as_deref() == Some("Replace HTML brief with edited source."))
        );
        rt.update(|s, _| s.save_plan());
        step(&mut rt);
        assert!(has_live(&rt, "plan-reload"));
        assert!(rt.elements().iter().any(|e| {
            e.text
                .as_deref()
                .is_some_and(|t| t.contains("changed since you opened it"))
        }));
        rt.update(|s, _| s.save_plan());
        assert!(jobs.try_recv().is_err());

        // Reload and save with fresh version v2 succeeds.
        rt.update(|s, _| {
            s.navigation.work.planning = None;
            s.reload_work();
        });
        step(&mut rt);
        let _ = jobs.try_recv(); // follow lookup
        rt.update(|s, _| {
            s.plan_task(false);
            let d = s.navigation.work.planning.as_mut().unwrap();
            d.brief = TextEdit::new(raw_v1);
            s.save_plan();
            s.save_plan();
        });
        step(&mut rt);
        assert!(
            rt.elements()
                .iter()
                .any(|e| e.text.as_deref() == Some("Saved. Reload work to see changes."))
        );
        server.join().unwrap();
    }

    #[test]
    fn follow_toggle_error_preserves_detail_and_review_opens_you() {
        let (s, jobs) = state();
        let mut rt = Runtime::new(s, crate::view, (720., 580.), Env::new(false, 2.));
        rt.update(|s, tx| s.go_new(crate::route::Route::task("t1"), tx));
        let _ = jobs.try_recv().unwrap();
        let raw = json(r#"{"task":{"id":"t1","teamId":"team-1","ownerAgentId":null,"title":"Ship","description":null,"descriptionFormat":"markdown","doneWhen":[],"state":"review","dependencies":null,"threadId":"th-1","reviewMessageId":"rev-1","notes":null,"reasons":[],"paused":null,"need":"review"},"ancestors":[],"children":[],"openBelow":{"input":0,"review":0},"threadId":"th-1"}"#).unwrap();
        let detail = TaskDetail::parse(&raw, "t1").unwrap();
        assert_eq!(detail.review_message_id.as_deref(), Some("rev-1"));
        let killed = json(r#"{"task":{"id":"t1","teamId":"team-1","ownerAgentId":null,"title":"Ship","description":null,"descriptionFormat":"markdown","doneWhen":[],"state":"killed","dependencies":null,"threadId":"th-1","reviewMessageId":"rev-1","notes":null,"reasons":[],"paused":null,"need":null},"ancestors":[],"children":[],"openBelow":{"input":0,"review":0},"threadId":"th-1"}"#).unwrap();
        assert_eq!(
            TaskDetail::parse(&killed, "t1").unwrap().review_message_id,
            None
        );
        let has = |rt: &Runtime<State>, k: &str| {
            rt.elements()
                .iter()
                .any(|e| !e.exiting && e.key.as_deref() == Some(k))
        };

        rt.update(|s, _| {
            s.navigation.work.pending = None;
            s.navigation.work.selected = Some("t1".into());
            s.navigation.work.detail = Some(detail);
            s.navigation.work.followed = Some(false);
        });
        rt.frame(1. / 60.);
        assert!(has(&rt, "work-follow") && has(&rt, "work-review"));

        rt.update(|s, _| s.follow_work());
        let Command::Screen(sess, job) = jobs.try_recv().unwrap() else {
            panic!()
        };
        job(&Client::new(), &sess, &|| false);
        rt.update(|s, tx| assert!(s.poll_screen(tx)));
        assert!(
            rt.state.navigation.work.detail.is_some()
                && rt.state.navigation.work.follow_notice.is_some()
        );

        rt.update(|s, tx| s.open_card(("th-1".into(), "rev-1".into()), tx));
        rt.frame(1. / 60.);
        assert_eq!(rt.state.navigation.destination, Destination::Home);
        assert!(rt.state.you.open && has(&rt, "you-back"));
        let Command::You(_, crate::you::Request::Card(addr, crate::you::Action::Open), _) =
            jobs.try_recv().unwrap()
        else {
            panic!()
        };
        assert_eq!(addr, ("th-1".into(), "rev-1".into()));

        rt.update(|s, tx| s.go_new(crate::route::Route::task("t1"), tx));
        let _ = jobs.try_recv().unwrap();
        rt.state.you.open = false;
        rt.state.status.as_mut().unwrap().user = "other".into();
        rt.update(|s, tx| s.open_card(("th-1".into(), "rev-1".into()), tx));
        assert_eq!(rt.state.navigation.destination, Destination::Home);
        assert!(!rt.state.you.open && jobs.try_recv().is_err());
    }
}

impl Panel {
    pub(crate) fn task_id(&self) -> Option<String> {
        self.detail
            .as_ref()
            .filter(|d| self.selected.as_deref() == Some(d.task.id.as_str()))
            .map(|d| d.task.id.clone())
    }
}
