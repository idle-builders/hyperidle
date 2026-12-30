use hyperidle_pg::Transaction;
use serde_json::{Value, json};

/// Each copy of the server listens here, on the channel named after its schema.
pub const CHANNEL: &str = "SELECT 'hyperidle_' || quote_ident(current_schema())::regnamespace::oid";
const ANNOUNCE: &str =
    "SELECT pg_notify('hyperidle_' || quote_ident(current_schema())::regnamespace::oid, payload)
 FROM unnest($1::text[]) payload";
/// `write`, telling in the same statement every copy that the lists of people changed.
pub fn telling_users(write: &str) -> String {
    format!(
        "WITH done AS ({write})
         SELECT pg_notify('hyperidle_' || quote_ident(current_schema())::regnamespace::oid,
                          '[\"users\",null,0]')"
    )
}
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
        let data = event.data;
        let id = data["objectId"].as_str().unwrap_or_default();
        let thread = (data["object"] == "thread").then(|| id.to_owned());
        self.events |= event.queued;
        for topic in event.topics {
            self.topic(topic, thread.clone());
        }
        match data["object"].as_str() {
            Some("document") => {
                self.changed(format!("document:{id}"));
                self.changed("documents".into());
            }
            Some("thread") => {
                self.changed(format!("thread:{id}"));
                self.topic("conversations".into(), thread);
            }
            // Every list of people, and the person's own page.
            Some("user") => {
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
    object: &str,
    tx: &Transaction<'_>,
    actor: &str,
    now: &str,
    kind: &str,
    before: Option<Value>,
    after: Value,
) -> Result<crate::changes::Event, Error> {
    let id = after["id"]
        .as_str()
        .ok_or_else(|| unavailable("record_change: missing object id"))?
        .to_owned();
    record_at(object, &id, tx, actor, now, kind, before, after, None).await
}
pub async fn append(
    object: &str,
    id: &str,
    tx: &Transaction<'_>,
    actor: &str,
    now: &str,
    kind: &str,
    before: Option<Value>,
    after: Value,
) -> Result<Value, Error> {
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
    Ok(
        json!({"id":change,"object":object,"objectId":id,"kind":kind,"actor":actor,"before":before,"after":after,"at":now}),
    )
}
pub async fn notify(
    tx: &Transaction<'_>,
    mut data: Value,
    woke: Option<&str>,
) -> Result<Event, Error> {
    let field = |k: &str| {
        data[k]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| unavailable(format!("notify: missing {k}")))
    };
    let (change, object, id, kind) = (
        field("id")?,
        field("object")?,
        field("objectId")?,
        field("kind")?,
    );
    let queued = crate::events::enqueue(tx, &change).await?;
    let notices = crate::notices::stage(tx, &data, woke).await?;
    data["kind"] = json!(format!("{object}.{kind}"));
    let topics = task_topics(tx, &object, &id, &kind, &data["after"]).await?;
    Ok(Event {
        data,
        notices,
        topics,
        queued,
    })
}
pub async fn record_at(
    object: &str,
    id: &str,
    tx: &Transaction<'_>,
    actor: &str,
    now: &str,
    kind: &str,
    before: Option<Value>,
    after: Value,
    woke: Option<&str>,
) -> Result<crate::changes::Event, Error> {
    let data = append(object, id, tx, actor, now, kind, before, after).await?;
    notify(tx, data, woke).await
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
    pub data: Value,
    pub notices: Vec<String>,
}
impl Event {
    /// An agent that came or changed with something else. The runner that will hold it listens
    /// for people, not yet for this one.
    pub fn agent(id: &str, now: &str) -> Self {
        Self {
            topics: vec![],
            queued: false,
            data: json!({"object":"user","objectId":id,"kind":"user.changed","at":now}),
            notices: vec![],
        }
    }
}
