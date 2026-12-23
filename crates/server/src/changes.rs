use serde_json::{Value, json};
use tokio_postgres::Transaction;
pub enum Error {
    Problems(Vec<Value>),
    Unavailable,
}
impl From<tokio_postgres::Error> for Error {
    fn from(_: tokio_postgres::Error) -> Self {
        Self::Unavailable
    }
}
pub fn problem(p: Value) -> Error {
    Error::Problems(vec![p])
}
pub struct Saved {
    pub view: Value,
    pub events: Vec<crate::changes::Event>,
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
    let id = after["id"].as_str().ok_or(Error::Unavailable)?.to_owned();
    record_at(object, &id, tx, actor, now, kind, before, after).await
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
) -> Result<crate::changes::Event, Error> {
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
    crate::events::enqueue(tx, &change).await?;
    let mut data = json!({"id":change,"object":object,"objectId":id,"kind":kind,"actor":actor,"before":before,"after":after,"at":now});
    let notices = crate::notices::stage(tx, &data).await?;
    data["kind"] = json!(format!("{object}.{kind}"));
    Ok(Event { data, notices })
}
pub struct Event {
    pub data: Value,
    pub notices: Vec<(String, String)>,
}
impl Event {
    pub fn publish(self, inbox: &crate::Inbox) {
        let event = self.data;
        match event["object"].as_str() {
            Some("document") => inbox.document(event),
            Some("thread") => inbox.thread(event),
            Some("task") => {
                inbox.changed("tasks".into());
                inbox.changed(format!("task:{}", event["objectId"].as_str().unwrap()))
            }
            _ => {}
        }
        for (person, id) in self.notices {
            inbox.inserted(person, id)
        }
    }
}
