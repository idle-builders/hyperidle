use hyperidle_pg::{Error, GenericClient};
use serde_json::{Value, json};

/// Returns None only when an explicit profile ID was not found.
pub async fn open(
    db: &impl GenericClient,
    actor: &str,
    target: Option<&str>,
    unread: bool,
) -> Result<Option<Value>, Error> {
    let id = target.unwrap_or(actor);
    let user = if id.is_empty() {
        None
    } else {
        crate::directory::rows(db, &json!({"ids":[id]}), false)
            .await?
            .pop()
    };
    let Some(user) = user else {
        return Ok(target
            .is_none()
            .then(|| json!({"user":null,"documentIds":[],"follows":[],"inbox":null})));
    };
    let documents = db
        .query(
            "SELECT id,slot FROM (
 SELECT id,slot,status,position,title FROM documents
 WHERE parent_kind='agent' AND parent_id=$1
  AND (scope_kind<>'user' OR slot<>'ordinary' OR scope_id=$1
   OR EXISTS(SELECT 1 FROM users u WHERE u.id=scope_id AND u.owner_user_id=$1))
 ORDER BY position,title LIMIT 200
 ) d WHERE status<>'archived' AND (slot='agent_file' OR ($2 AND slot IN ('skill','rule')))
 ORDER BY position,title",
            &[&id, &(user["kind"] == "ai")],
        )
        .await?
        .iter()
        .map(|row| Ok(json!({"id":row.try_get::<_,&str>(0)?,"slot":row.try_get::<_,&str>(1)?})))
        .collect::<Result<Vec<_>, Error>>()?;
    let follows = db
        .query(
            "SELECT id,event,object_id,paused FROM follows WHERE user_id=$1",
            &[&id],
        )
        .await?
        .iter()
        .map(|row| {
            Ok(json!({
                "id": row.try_get::<_, &str>(0)?,
                "event": row.try_get::<_, Option<&str>>(1)?,
                "objectId": row.try_get::<_, Option<&str>>(2)?,
                "paused": row.try_get::<_, bool>(3)?,
            }))
        })
        .collect::<Result<Vec<_>, Error>>()?;
    let inbox = if id == actor {
        Some(crate::inbox_rows::visible(db, actor, unread).await?)
    } else {
        None
    };
    Ok(Some(
        json!({"user":user,"documentIds":documents,"follows":follows,"inbox":inbox}),
    ))
}
