use hyperidle_domain::access::{can_read_document, can_read_thread};
use std::collections::HashSet;
use tokio_postgres::{Error, GenericClient, Row};

/// What [`readable`] judges a conversation `t` by, with the join [`DOCUMENT`]; `$1` is who asks.
pub(crate) const COLUMNS: &str =
    "t.host_kind,t.participants,d.parent_kind,d.scope_kind,d.scope_id,d.slot,
 CASE WHEN d.scope_id=$1 OR EXISTS(SELECT FROM users u WHERE u.id=d.scope_id AND u.owner_user_id=$1)
 THEN d.scope_id END AS subject";
pub(crate) const DOCUMENT: &str =
    "LEFT JOIN (SELECT id AS document_id,parent_kind,scope_kind,scope_id,slot FROM documents) d
 ON t.host_kind='document' AND t.host_id=d.document_id";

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
            &format!("SELECT t.id,{COLUMNS} FROM threads t {DOCUMENT} WHERE t.deleted_at IS NULL AND t.id=ANY($2)"),
            &[&actor, &ids],
        )
        .await?;
    let mut visible = HashSet::new();
    for row in rows {
        if readable(&row, actor, subscribing)? {
            visible.insert(row.try_get("id")?);
        }
    }
    Ok(visible)
}

/// The conversation as [`COLUMNS`] has it, unless a document hosts it: then its row judges
/// everybody.
pub(crate) async fn of_everyone(
    db: &tokio_postgres::Client,
    thread: &str,
) -> Result<Option<Row>, Error> {
    let sql = format!(
        "SELECT {COLUMNS} FROM threads t {DOCUMENT}
         WHERE t.id=$2 AND t.host_kind<>'document' AND t.deleted_at IS NULL"
    );
    db.query_opt(&sql, &[&"", &thread]).await
}

/// Whether `actor` may read the conversation of a row holding [`COLUMNS`].
pub(crate) fn readable(row: &Row, actor: &str, subscribing: bool) -> Result<bool, Error> {
    if actor.is_empty() {
        return Ok(false);
    }
    let host: &str = row.try_get("host_kind")?;
    let members: Vec<String> = if host == "document" {
        vec![]
    } else {
        match serde_json::from_str(row.try_get("participants")?) {
            Ok(parts) => parts,
            Err(_) if subscribing => return Ok(false),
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
    Ok(can_read_thread(actor, host, &members, document))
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
