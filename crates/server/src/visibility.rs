use hyperidle_domain::access::{can_read_document, can_read_thread};
use std::collections::HashSet;
use tokio_postgres::{Client, Error};

/// Resolve hosts and the viewer's owned identities in one snapshot.
pub async fn threads(db: &Client, actor: &str, ids: &[String]) -> Result<HashSet<String>, Error> {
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
        let members: Vec<String> =
            serde_json::from_str(row.try_get("participants")?).unwrap_or_default();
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
        if can_read_thread(actor, row.try_get("host_kind")?, &members, document) {
            visible.insert(row.try_get("id")?);
        }
    }
    Ok(visible)
}
