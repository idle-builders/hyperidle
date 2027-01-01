use hyperidle_pg::Transaction;
use serde_json::{Value, json};

/// Each copy of the server listens here, on the channel named after its schema.
pub const CHANNEL: &str = "SELECT 'hyperidle_' || quote_ident(current_schema())::regnamespace::oid";
pub const ANNOUNCE: &str =
    "SELECT pg_notify('hyperidle_' || quote_ident(current_schema())::regnamespace::oid, payload)
 FROM unnest($1::text[]) payload";
/// The payload that says some key has ended. Any other is a topic, a conversation and a number.
pub const KEYS: &str = "keys";

/// What a transaction has to tell. PostgreSQL passes it on to every copy of the server
/// exactly when the transaction commits.
#[derive(Default)]
pub struct Said {
    payloads: Vec<String>,
    /// Something now waits for event delivery.
    pub events: bool,
}
impl Said {
    /// `thread` is the conversation the change is in: who may not see it does not hear of it
    /// under a topic that everybody follows.
    fn topic(&mut self, topic: String, thread: Option<String>) {
        // Nobody can follow a longer one, and PostgreSQL carries 8,000 bytes at most.
        if topic.len() <= crate::live::LONGEST_TOPIC {
            // Numbered, as PostgreSQL drops a payload a transaction has sent already: each
            // change is told, as often as it was made.
            let number = self.payloads.len();
            self.payloads
                .push(json!([topic, thread, number]).to_string());
        }
    }
    pub fn changed(&mut self, topic: String) {
        self.topic(topic, None);
    }
    fn inserted(&mut self, recipient: String) {
        self.changed(format!("user:{recipient}"));
    }
    /// Every copy ends those of its connections whose key no longer holds.
    pub fn keys(&mut self) {
        self.payloads.push(KEYS.into());
    }
    pub fn effects(&mut self, effects: Effects) {
        for event in effects.events {
            self.event(event)
        }
        for agent in effects.nudges {
            self.inserted(agent)
        }
    }
    pub fn event(&mut self, event: Event) {
        let id = &event.id;
        let thread = (event.object == "thread").then(|| id.to_owned());
        self.events |= event.queued;
        for topic in event.topics {
            self.topic(topic, thread.clone());
        }
        match event.object {
            "document" => {
                self.changed(format!("document:{id}"));
                self.changed("documents".into());
            }
            "thread" => {
                self.changed(format!("thread:{id}"));
                self.topic("conversations".into(), thread);
            }
            // Every list of people, and the person's own page.
            "user" => {
                self.changed("users".into());
                self.changed(format!("user:{id}"));
            }
            _ => {}
        }
        for person in event.notices {
            self.inserted(person)
        }
    }
    pub async fn commit(self, tx: Transaction<'_>) -> Result<(), hyperidle_pg::Error> {
        if self.payloads.is_empty() {
            tx.commit().await
        } else {
            tx.commit_after(ANNOUNCE, &[&self.payloads]).await
        }
    }
}
pub enum Error {
    Problems(Vec<Value>),
    Unavailable,
}
impl From<hyperidle_pg::Error> for Error {
    fn from(error: hyperidle_pg::Error) -> Self {
        crate::log_cause(&error);
        Self::Unavailable
    }
}
/// One refusal as an action answers it.
pub fn issue(code: &str, message: impl AsRef<str>, path: impl AsRef<str>) -> Value {
    json!({"code": code, "message": message.as_ref(), "path": path.as_ref()})
}
pub fn problem(p: Value) -> Error {
    Error::Problems(vec![p])
}
pub fn unavailable(cause: impl std::fmt::Display) -> Error {
    crate::log_unexpected(cause);
    Error::Unavailable
}
/// Runs a step by itself, as the old server committed it: one that fails takes
/// back nothing but its own writes. The outer error means nothing can be kept.
pub async fn alone<T, E>(
    tx: &Transaction<'_>,
    step: impl Future<Output = Result<T, E>>,
) -> Result<Result<T, E>, hyperidle_pg::Error> {
    tx.batch_execute("SAVEPOINT alone").await?;
    let done = step.await;
    tx.batch_execute(match done {
        Ok(_) => "RELEASE SAVEPOINT alone",
        Err(_) => "ROLLBACK TO SAVEPOINT alone; RELEASE SAVEPOINT alone",
    })
    .await?;
    Ok(done)
}
impl From<Error> for crate::Failure {
    fn from(error: Error) -> Self {
        match error {
            Error::Problems(problems) => crate::refused(problems),
            Error::Unavailable => crate::server_error(),
        }
    }
}
pub struct Saved {
    pub view: Value,
    pub events: Vec<crate::changes::Event>,
}
impl Saved {
    pub fn answer(self) -> (Value, Effects) {
        let effects = Effects {
            events: self.events,
            nudges: vec![],
        };
        (self.view, effects)
    }
}
/// What there is to tell of a change.
#[derive(Default)]
pub struct Effects {
    pub events: Vec<Event>,
    /// Who got something in their inbox.
    pub nudges: Vec<String>,
}
pub async fn record_change(
    object: &'static str,
    tx: &Transaction<'_>,
    actor: &str,
    now: &str,
    kind: &'static str,
    before: Option<Value>,
    after: Value,
) -> Result<crate::changes::Event, Error> {
    let id = after["id"]
        .as_str()
        .ok_or_else(|| unavailable("record_change: missing object id"))?
        .to_owned();
    record_at(object, &id, tx, actor, now, kind, before, after, None).await
}
/// A row of `changes`, as it was written.
pub struct Change {
    pub id: String,
    pub object: &'static str,
    pub object_id: String,
    pub kind: &'static str,
    pub actor: String,
    pub before: Option<Value>,
    pub after: Value,
    pub at: String,
}
pub async fn append(
    object: &'static str,
    id: &str,
    tx: &Transaction<'_>,
    actor: &str,
    now: &str,
    kind: &'static str,
    before: Option<Value>,
    after: Value,
) -> Result<Change, Error> {
    let change: String = tx
        .query_one(
            r#"INSERT INTO changes(id,object,object_id,kind,actor,"before","after",at)
 VALUES(gen_random_uuid()::text,$7,$1,$2,$3,$4,$5,$6) RETURNING id"#,
            &[
                &id,
                &kind,
                &actor,
                &before.as_ref().map(Value::to_string),
                &after.to_string(),
                &now,
                &object,
            ],
        )
        .await?
        .try_get(0)?;
    Ok(Change {
        id: change,
        object,
        object_id: id.to_owned(),
        kind,
        actor: actor.to_owned(),
        before,
        after,
        at: now.to_owned(),
    })
}
pub async fn notify(
    tx: &Transaction<'_>,
    change: Change,
    woke: Option<&str>,
) -> Result<Event, Error> {
    let queued = crate::events::enqueue(tx, &change.id).await?;
    let notices = crate::notices::stage(tx, &change, woke).await?;
    let topics = task_topics(
        tx,
        change.object,
        &change.object_id,
        change.kind,
        &change.after,
    )
    .await?;
    Ok(Event {
        change: change.id,
        object: change.object,
        id: change.object_id,
        notices,
        topics,
        queued,
    })
}
pub async fn record_at(
    object: &'static str,
    id: &str,
    tx: &Transaction<'_>,
    actor: &str,
    now: &str,
    kind: &'static str,
    before: Option<Value>,
    after: Value,
    woke: Option<&str>,
) -> Result<crate::changes::Event, Error> {
    let change = append(object, id, tx, actor, now, kind, before, after).await?;
    notify(tx, change, woke).await
}
async fn task_topics(
    tx: &Transaction<'_>,
    object: &str,
    id: &str,
    kind: &str,
    after: &Value,
) -> Result<Vec<String>, Error> {
    let mut topics = Vec::new();
    match (object, kind) {
        ("task", _) => topics.push("tasks".into()),
        ("thread", "message" | "changed") => {}
        _ => return Ok(topics),
    }
    // Walk from every task that shares this discussion. Overlapping paths
    // yield one update per open task, even on damaged, cyclic trees.
    let rows = tx
        .query(
            "WITH RECURSIVE chain(id,parent,depth) AS (
       SELECT id,parent_task_id,0 FROM tasks WHERE
          ($1='task' AND id=$2) OR ($1='thread' AND thread_id=$2)
       UNION SELECT p.id,p.parent_task_id,c.depth+1 FROM chain c JOIN tasks p ON p.id=c.parent
       WHERE c.depth<32)
       SELECT id FROM chain GROUP BY id ORDER BY min(depth),id",
            &[&object, &id],
        )
        .await?;
    for row in rows {
        topics.push(format!("task:{}", row.try_get::<_, &str>(0)?));
    }
    if object == "task"
        && kind == "changed"
        && after.get("paused") == Some(&Value::Null)
        && let Some(row) = tx
            .query_opt(
                "SELECT owner_agent_id FROM tasks WHERE id=$1 AND owner_agent_id IS NOT NULL AND owner_agent_id <> ''",
                &[&id],
            )
            .await?
    {
        topics.push(format!("user:{}", row.try_get::<_, &str>(0)?));
    }
    Ok(topics)
}
pub struct Event {
    topics: Vec<String>,
    queued: bool,
    /// The row of `changes`; empty where none was written.
    pub change: String,
    object: &'static str,
    id: String,
    pub notices: Vec<String>,
}
impl Event {
    /// A document's text moved under who types in it. Nobody else hears of it yet.
    pub fn typing(document: &str) -> Self {
        Self {
            topics: vec![format!("typing:{document}")],
            queued: false,
            change: String::new(),
            object: "typing",
            id: document.to_owned(),
            notices: vec![],
        }
    }
    /// Who has a document open reads it again; nothing of it changed for history.
    pub fn document(id: &str) -> Self {
        Self {
            object: "document",
            ..Self::agent(id)
        }
    }
    /// An agent that came or changed with something else. The runner that will hold it listens
    /// for people, not yet for this one.
    pub fn agent(id: &str) -> Self {
        Self {
            topics: vec![],
            queued: false,
            change: String::new(),
            object: "user",
            id: id.to_owned(),
            notices: vec![],
        }
    }
}
