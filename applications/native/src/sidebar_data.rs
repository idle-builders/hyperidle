//! What the sidebar loads: the old `Sidebar.tsx`'s five reads, handed to the rules in
//! `sidebar_lists` as their rows.

use crate::{
    app::Session,
    load::Load,
    local::Connection,
    reader::string,
    sidebar_lists::{
        Change, DocRow, Names, Notification, Paused, TaskRow, Team, ThreadRow, names_of, teams_of,
    },
};
use hyperidle_domain::{needs::Need, transitions::TaskState};
use rune::Waker;
use serde_json::Value;
use std::collections::BTreeSet;

pub struct SidebarData {
    you: String,
    me: Load,
    users: Load,
    threads: Load,
    tasks: Load,
    docs: Load,
    revision: u64,
    docs_reads: u64,
}

fn rows(value: Option<&Value>) -> impl Iterator<Item = &Value> {
    value.and_then(Value::as_array).into_iter().flatten()
}

fn flag(value: &Value, field: &str) -> bool {
    value.get(field).and_then(Value::as_bool) == Some(true)
}

fn number(value: &Value, field: &str) -> i64 {
    value.get(field).and_then(Value::as_i64).unwrap_or(0)
}

pub(crate) fn need(value: &Value) -> Option<Need> {
    match string(value, "need")? {
        "stuck" => Some(Need::Stuck),
        "input" => Some(Need::Input),
        "review" => Some(Need::Review),
        _ => None,
    }
}

pub(crate) fn paused(value: &Value) -> Option<Paused> {
    match string(value, "paused")? {
        "hold" => Some(Paused::Hold),
        "stopped" => Some(Paused::Stopped),
        _ => None,
    }
}

pub(crate) fn task_state(value: &Value) -> Option<TaskState> {
    use TaskState::*;
    let state = string(value, "state")?;
    [
        Proposed, Accepted, Hold, InProgress, Blocked, Review, Done, Killed,
    ]
    .into_iter()
    .find(|s| s.as_str() == state)
}

fn thread(t: &Value) -> Option<ThreadRow<'_>> {
    Some(ThreadRow {
        id: string(t, "id")?,
        title: string(t, "computedTitle")?,
        last_active_at: string(t, "lastActiveAt")?,
        last_sender_id: string(t, "lastSenderId"),
        last_message_preview: string(t, "lastMessagePreview"),
        mentions_you: flag(t, "mentionsYou"),
        need: need(t),
        pinned: flag(t, "pinned"),
        position: number(t, "position"),
        resolved: string(t, "resolvedAt").is_some(),
    })
}

fn task(t: &Value) -> Option<TaskRow<'_>> {
    Some(TaskRow {
        id: string(t, "id")?,
        parent_id: string(t, "parentTaskId"),
        team_id: string(t, "teamId")?,
        owner_id: string(t, "ownerAgentId"),
        title: string(t, "title")?,
        state: task_state(t)?,
        need: need(t),
        paused: paused(t),
        updated_at: string(t, "updatedAt")?,
        archived: string(t, "archivedAt").is_some(),
        position: number(t, "position"),
    })
}

fn doc(d: &Value) -> Option<DocRow<'_>> {
    Some(DocRow {
        id: string(d, "id")?,
        title: string(d, "title")?,
        proposed: string(d, "status") == Some("proposed"),
        html: string(d, "format") == Some("html"),
        updated_by: string(d, "updatedBy")?,
        updated_at: string(d, "updatedAt")?,
        scope_id: string(d, "scopeId"),
        parent_kind: string(d, "parentKind"),
        parent_id: string(d, "parentId"),
        position: number(d, "position"),
        icon: string(d, "icon"),
    })
}

/// Every one of a person's rows is about a change: one without is left out.
fn notification(row: &Value) -> Option<Notification<'_>> {
    let c = row.get("change")?;
    let after = c.get("after");
    let after_field = |field| after.and_then(|a| string(a, field));
    Some(Notification {
        id: string(row, "id")?,
        read: string(row, "readAt").is_some(),
        change: Change {
            object: string(c, "object")?,
            object_id: string(c, "objectId")?,
            kind: string(c, "kind")?,
            actor: string(c, "actor")?,
            at: string(c, "at")?,
            state: after_field("state"),
            status: after_field("status"),
            message_type: after_field("type"),
            refs: after.and_then(|a| a.get("payload")?.get("refs")),
        },
    })
}

impl SidebarData {
    pub fn new(session: &Session, wake: Waker) -> Self {
        let load = |action, input, topics: &[&str]| {
            Load::new(&session.link, action, input, topics, wake.clone())
        };
        Self {
            you: session.user.clone(),
            me: load("open_user", "{}", &[&format!("user:{}", session.user)]),
            // A new run owner arrives with a task update.
            users: load("search_users", r#"{"runs":true}"#, &["users", "tasks"]),
            threads: load("search_threads", "{}", &["conversations", "tasks", "users"]),
            tasks: load("search_tasks", "{}", &["tasks"]),
            docs: Load::viewing(
                Some("list"),
                &session.link,
                "search_documents",
                r#"{"inTree":true,"scopeKind":"team","slot":"ordinary"}"#,
                &["documents"],
                wake.clone(),
            ),
            revision: 0,
            docs_reads: 0,
        }
    }

    #[cfg(test)]
    pub(crate) fn reading_tasks(&self) -> bool {
        self.tasks.pending()
    }

    #[cfg(test)]
    pub(crate) fn loading(&self) -> bool {
        self.me.pending()
            || self.users.pending()
            || self.threads.pending()
            || self.tasks.pending()
            || self.docs.pending()
    }

    fn loads(&mut self) -> [&mut Load; 5] {
        [
            &mut self.me,
            &mut self.users,
            &mut self.threads,
            &mut self.tasks,
            &mut self.docs,
        ]
    }

    /// What the live connection must listen to.
    pub fn topics(&self) -> BTreeSet<String> {
        [
            &self.me,
            &self.users,
            &self.threads,
            &self.tasks,
            &self.docs,
        ]
        .into_iter()
        .flat_map(|load| load.topics().iter().cloned())
        .collect()
    }

    pub fn changed(&mut self, topic: &str) {
        for load in self.loads() {
            load.changed(topic);
        }
    }

    /// Everything again, as after a reconnect.
    pub fn reload(&mut self) {
        for load in self.loads() {
            load.reload();
        }
    }

    /// Points every read at the workspace's new address without losing what is shown, and reads
    /// again. Does nothing when the link is unchanged.
    pub fn reconnect(&mut self, link: &Connection) {
        for load in self.loads() {
            load.reconnect(link);
        }
    }

    /// Takes what has arrived. Returns whether anything did.
    pub fn poll(&mut self) -> bool {
        let [me, users, threads, tasks, docs] = self.loads();
        // Each load is asked once: asked twice, an answer arriving in between would not be counted.
        let listed = docs.poll();
        let changed = me.poll() | users.poll() | threads.poll() | tasks.poll() | listed;
        if listed && self.docs.problem().is_none() {
            self.docs_reads += 1;
        }
        if changed {
            self.revision = self.revision.wrapping_add(1);
        }
        changed
    }

    /// How many times the documents have been answered.
    pub fn docs_reads(&self) -> u64 {
        self.docs_reads
    }

    /// Bumps whenever any sidebar read lands a new answer.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn you(&self) -> &str {
        &self.you
    }

    /// Whether your own row, or a refusal of it, has arrived.
    pub fn answered(&self) -> bool {
        self.me.data().is_some() || self.me.problem().is_some()
    }

    /// The signed-in person's full name.
    pub fn your_name(&self) -> &str {
        self.me
            .data()
            .and_then(|d| string(d.get("user")?, "name"))
            .unwrap_or("")
    }

    pub fn users(&self) -> impl Iterator<Item = &Value> {
        rows(self.users.data())
    }

    /// Everyone, once they have been read.
    pub fn people(&self) -> Option<impl Iterator<Item = &Value>> {
        self.users.data().map(|data| rows(Some(data)))
    }

    /// Opening a conversation reads its people again (Thread.tsx).
    pub fn reload_users(&mut self) {
        self.users.reload();
    }

    /// So does a change of the open one.
    pub fn users_changed(&mut self) {
        self.users.reload_later();
    }

    pub fn names(&self) -> Names {
        names_of(
            rows(self.users.data())
                .filter_map(|u| Some((string(u, "id")?, string(u, "name")?, flag(u, "run")))),
        )
    }

    pub fn teams(&self) -> Vec<Team> {
        teams_of(self.memberships())
    }

    /// One of [`Self::teams`], without making the others.
    pub fn team(&self, id: &str) -> Option<Team> {
        let (id, name) = self.memberships().filter(|team| team.0 == id).last()?;
        Some(Team {
            id: id.to_owned(),
            name: name.to_owned(),
        })
    }

    fn memberships(&self) -> impl Iterator<Item = (&str, &str)> {
        rows(self.users.data())
            .filter(|u| !flag(u, "run"))
            .flat_map(|u| rows(u.get("teams")))
            .filter_map(|t| Some((string(t, "id")?, string(t, "name")?)))
    }

    pub fn inbox(&self) -> Vec<Notification<'_>> {
        let inbox = self.me.data().and_then(|d| d.get("inbox"));
        rows(inbox).filter_map(notification).collect()
    }

    /// `None` until the first answer, as for tasks and documents.
    pub fn threads(&self) -> Option<Vec<ThreadRow<'_>>> {
        self.threads
            .data()
            .map(|d| rows(Some(d)).filter_map(thread).collect())
    }

    pub fn tasks(&self) -> Option<Vec<TaskRow<'_>>> {
        self.tasks
            .data()
            .map(|d| rows(Some(d)).filter_map(task).collect())
    }

    pub fn docs(&self) -> Option<Vec<DocRow<'_>>> {
        self.docs
            .data()
            .map(|d| rows(Some(d)).filter_map(doc).collect())
    }

    /// The bell's number.
    #[cfg(test)]
    pub fn unread(&self) -> usize {
        self.inbox().iter().filter(|n| !n.read).count()
    }

    /// Questions and reviews waiting on you.
    pub fn waiting(&self) -> usize {
        rows(self.threads.data())
            .filter(|t| need(t).is_some())
            .count()
    }
}

#[cfg(test)]
#[path = "sidebar_data_tests.rs"]
pub(crate) mod tests;
