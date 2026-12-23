use hyperidle_domain::access::{can_read_document, can_read_thread};
use std::collections::HashSet;
use tokio_postgres::{Error, GenericClient};

/// Resolve hosts and the viewer's owned identities in one snapshot.
pub async fn threads(
    db: &impl GenericClient,
    actor: &str,
    ids: &[String],
) -> Result<HashSet<String>, Error> {
    visible_threads(db, actor, ids, false).await
}

// HTTP reads use an empty membership list on corrupt rows. Socket subscriptions
// require a well-formed list even on shared hosts.
async fn visible_threads(
    db: &impl GenericClient,
    actor: &str,
    ids: &[String],
    subscribing: bool,
) -> Result<HashSet<String>, Error> {
    if ids.is_empty() || actor.is_empty() {
        return Ok(HashSet::new());
    }
    let rows = db
        .query(
            "SELECT t.id, t.host_kind, t.participants, d.parent_kind,
 d.scope_kind,d.scope_id,d.slot,
 CASE WHEN d.scope_id=$2 OR EXISTS(SELECT FROM users u WHERE u.id=d.scope_id AND u.owner_user_id=$2)
 THEN d.scope_id END AS subject
 FROM threads t LEFT JOIN documents d ON t.host_kind='document' AND t.host_id=d.id
 WHERE t.deleted_at IS NULL AND t.id=ANY($1)",
            &[&ids, &actor],
        )
        .await?;
    let mut visible = HashSet::new();
    for row in rows {
        let host: &str = row.try_get("host_kind")?;
        let members: Vec<String> = if host == "document" {
            vec![]
        } else {
            match serde_json::from_str(row.try_get("participants")?) {
                Ok(parts) => parts,
                Err(_) if subscribing => continue,
                Err(_) => vec![],
            }
        };
        let members = if members.iter().any(String::is_empty) {
            vec![]
        } else {
            members.iter().map(String::as_str).collect()
        };
        let document = match (
            row.try_get::<_, Option<&str>>("scope_kind")?,
            row.try_get::<_, Option<&str>>("slot")?,
        ) {
            (Some(scope), Some(slot)) if actor != "system:propagation" => {
                let subject: Option<&str> = row.try_get("subject")?;
                Some(can_read_document(
                    subject.as_slice(),
                    row.try_get("parent_kind")?,
                    scope,
                    row.try_get("scope_id")?,
                    slot,
                ))
            }
            _ => None,
        };
        if can_read_thread(actor, host, &members, document) {
            visible.insert(row.try_get("id")?);
        }
    }
    Ok(visible)
}

pub async fn topic(db: &tokio_postgres::Client, actor: &str, topic: &str) -> Result<bool, Error> {
    if actor.is_empty() {
        return Ok(false);
    }
    match topic {
        "sessions:running" | "tasks" | "users" | "conversations" | "documents" => Ok(true),
        _ => match topic.split_once(':').filter(|(_, id)| !id.is_empty()) {
            Some(("task", _)) => Ok(true),
            Some(("user", id)) => Ok(actor == id),
            Some(("thread", id)) => Ok(visible_threads(db, actor, &[id.to_owned()], true)
                .await?
                .contains(id)),
            Some(("document", id)) => {
                let sql = "SELECT parent_kind,scope_kind,scope_id,slot,CASE WHEN scope_id=$2 OR EXISTS(SELECT 1 FROM users WHERE id=d.scope_id AND owner_user_id=$2) THEN scope_id END FROM documents d WHERE d.id=$1";
                let Some(r) = db.query_opt(sql, &[&id, &actor]).await? else {
                    return Ok(false);
                };
                let s: Option<&str> = r.try_get(4)?;
                Ok(can_read_document(
                    s.as_slice(),
                    r.try_get(0)?,
                    r.try_get(1)?,
                    r.try_get(2)?,
                    r.try_get(3)?,
                ))
            }
            _ => Ok(false),
        },
    }
}
