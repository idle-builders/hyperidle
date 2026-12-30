use serde_json::{Value, json};
use tokio_postgres::Transaction;
pub enum Error {
    Problems(Vec<Value>),
    Unavailable,
}
impl From<tokio_postgres::Error> for Error {
    fn from(error: tokio_postgres::Error) -> Self {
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
) -> Result<Result<T, E>, tokio_postgres::Error> {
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
/// What there is to tell once a change is committed.
#[derive(Default)]
pub struct Effects {
    pub events: Vec<Event>,
    /// Who got something in their inbox, and which row.
    pub nudges: Vec<(String, String)>,
}
impl Effects {
    pub fn publish(self, inbox: &crate::Inbox) {
        for event in self.events {
            event.publish(inbox)
        }
        for (agent, id) in self.nudges {
            inbox.inserted(agent, id)
        }
    }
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
    crate::events::enqueue(tx, &change).await?;
    let notices = crate::notices::stage(tx, &data, woke).await?;
    data["kind"] = json!(format!("{object}.{kind}"));
    let topics = task_topics(tx, &object, &id, &kind, &data["after"]).await?;
    Ok(Event {
        data,
        notices,
        topics,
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
    pub data: Value,
    pub notices: Vec<(String, String)>,
}
impl Event {
    /// An agent that came or changed with something else. The runner that will hold it listens
    /// for people, not yet for this one.
    pub fn agent(id: &str, now: &str) -> Self {
        Self {
            topics: vec![],
            data: json!({"object":"user","objectId":id,"kind":"user.changed","at":now}),
            notices: vec![],
        }
    }
    pub fn publish(self, inbox: &crate::Inbox) {
        let event = self.data;
        if !self.topics.is_empty() {
            let data = json!({"id":event["id"],"object":event["object"],"objectId":event["objectId"],"actor":event["actor"],"at":event["at"]});
            for topic in self.topics {
                inbox.payload(topic, event["kind"].as_str().unwrap(), data.clone());
            }
        }
        match event["object"].as_str() {
            Some("document") => inbox.document(event),
            Some("thread") => inbox.thread(event),
            // Every list of people, and the person's own page.
            Some("user") => {
                let data = json!({"id":event["id"],"objectId":event["objectId"],"at":event["at"]});
                let own = format!("user:{}", event["objectId"].as_str().unwrap());
                for topic in ["users".into(), own] {
                    inbox.payload(topic, event["kind"].as_str().unwrap(), data.clone());
                }
            }
            _ => {}
        }
        for (person, id) in self.notices {
            inbox.inserted(person, id)
        }
    }
}
