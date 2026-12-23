use serde_json::{Value, json};
use tokio_postgres::types::{FromSql, Type};
use tokio_postgres::{Error, GenericClient};

const PAGE_SIZE: usize = 50;

struct ChangeJson(Value);

impl<'a> FromSql<'a> for ChangeJson {
    fn from_sql(
        ty: &Type,
        raw: &'a [u8],
    ) -> Result<Self, Box<dyn std::error::Error + Sync + Send>> {
        Ok(Self(serde_json::from_str(<&str>::from_sql(ty, raw)?)?))
    }

    fn accepts(ty: &Type) -> bool {
        <&str>::accepts(ty)
    }
}

/// Read an authenticated user's inbox, filling the page after thread visibility checks.
pub async fn visible(
    db: &impl GenericClient,
    actor: &str,
    unread: bool,
) -> Result<Vec<Value>, Error> {
    let page = if unread {
        "WHERE page.user_id = $1 AND (page.change_id IS NULL OR c.id IS NOT NULL) AND page.read_at IS NULL
         AND ($2::text IS NULL OR (page.priority, page.created_at, page.id) > ($4, $2, $3))
         ORDER BY page.priority, page.created_at, page.id"
    } else {
        "WHERE page.user_id = $1 AND (page.change_id IS NULL OR c.id IS NOT NULL) AND ($2::text IS NULL OR (page.created_at, page.id) < ($2, $3))
         AND $4::integer = 0
         ORDER BY page.created_at DESC, page.id DESC"
    };
    let query = format!(
        r#"SELECT page.id, page.reason, page.change_id, page.follow_id, page.object_id,
           page.created_at, page.seen_at, page.read_at, page.priority,
           c.object AS c_object, c.object_id AS c_object_id, c.kind AS c_kind,
           c.actor AS c_actor, c."before" AS c_before, c."after" AS c_after, c.at AS c_at,
           CASE WHEN c.object = 'thread' THEN c.object_id END AS thread_id
           FROM (
             SELECT inbox.*, CASE WHEN reason = 'task_stop' THEN 0 ELSE 1 END AS priority
             FROM inbox
           ) AS page
           LEFT JOIN changes c ON c.id = page.change_id
             AND (c.object <> 'document' OR EXISTS (
                SELECT FROM documents d WHERE d.id=c.object_id AND {visible}))
           {page} LIMIT {PAGE_SIZE}"#,
        visible = crate::document_rows::VISIBLE
    );

    let mut accepted = Vec::with_capacity(PAGE_SIZE);
    let mut cursor_at: Option<String> = None;
    let mut cursor_id: Option<String> = None;
    let mut cursor_priority = 0_i32;
    while accepted.len() < PAGE_SIZE {
        let batch = db
            .query(&query, &[&actor, &cursor_at, &cursor_id, &cursor_priority])
            .await?;
        let Some(last) = batch.last() else {
            break;
        };
        cursor_at = Some(last.try_get("created_at")?);
        cursor_id = Some(last.try_get("id")?);
        if unread {
            cursor_priority = last.try_get("priority")?;
        }

        let thread_ids: Vec<Option<String>> = batch
            .iter()
            .map(|row| row.try_get("thread_id"))
            .collect::<Result<_, _>>()?;
        let ids: Vec<String> = thread_ids.iter().flatten().cloned().collect();
        let allowed = crate::visibility::threads(db, actor, &ids).await?;
        let exhausted = batch.len() < PAGE_SIZE;
        for (row, thread_id) in batch.into_iter().zip(thread_ids) {
            if thread_id.is_none_or(|id| allowed.contains(&id)) {
                accepted.push(row);
                if accepted.len() == PAGE_SIZE {
                    break;
                }
            }
        }
        if exhausted {
            break;
        }
    }

    accepted
        .into_iter()
        .map(|row| {
            let change = match row.try_get::<_, Option<&str>>("change_id")? {
                Some(id) => json!({
                    "id": id,
                    "object": row.try_get::<_, &str>("c_object")?,
                    "objectId": row.try_get::<_, &str>("c_object_id")?,
                    "kind": row.try_get::<_, &str>("c_kind")?,
                    "actor": row.try_get::<_, &str>("c_actor")?,
                    "before": row.try_get::<_, Option<ChangeJson>>("c_before")?.map(|j| j.0),
                    "after": row.try_get::<_, ChangeJson>("c_after")?.0,
                    "at": row.try_get::<_, &str>("c_at")?,
                }),
                None => Value::Null,
            };
            Ok(json!({
                "id": row.try_get::<_, &str>("id")?,
                "reason": row.try_get::<_, &str>("reason")?,
                "change": change,
                "followId": row.try_get::<_, Option<&str>>("follow_id")?,
                "objectId": row.try_get::<_, Option<&str>>("object_id")?,
                "createdAt": row.try_get::<_, &str>("created_at")?,
                "seenAt": row.try_get::<_, Option<&str>>("seen_at")?,
                "readAt": row.try_get::<_, Option<&str>>("read_at")?,
            }))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio_postgres::NoTls;

    #[tokio::test]
    #[ignore = "requires HYPERIDLE_TEST_PG pointing at PostgreSQL"]
    async fn inbox_orders_and_fills_visible_pages() -> Result<(), Error> {
        let connection_string = std::env::var("HYPERIDLE_TEST_PG").unwrap();
        let (db, connection) = tokio_postgres::connect(&connection_string, NoTls).await?;
        tokio::spawn(connection);
        db.batch_execute(
            r#"
            CREATE TEMP TABLE inbox (
                id text PRIMARY KEY, user_id text, reason text, change_id text,
                follow_id text, object_id text, created_at text, seen_at text, read_at text
            );
            CREATE TEMP TABLE changes (
                id text PRIMARY KEY, object text, object_id text, kind text, actor text,
                "before" text, "after" text, at text
            );
            INSERT INTO changes VALUES
                ('hidden', 'thread', 'private', 'message', 'bob', NULL, 'invalid JSON', '000'),
                ('deleted', 'thread', 'gone', 'message', 'bob', NULL, 'invalid JSON', '000'),
                ('doc-priv', 'thread', 't-doc-priv', 'message', 'bob', NULL, 'invalid JSON', '000'),
                ('doc-own', 'thread', 't-doc-own', 'message', 'bob', NULL, '{"doc":1}', '045'),
                ('private-document','document','doc-bob','changed','bob',NULL,'invalid JSON','049'),
                ('task-ch', 'task', 'task-1', 'changed', 'bob', NULL, '{"state":"done"}', '046'),
                ('shown', 'thread', 'team', 'message', 'bob', '{"old":true}', '{"new":true}', '010');
            INSERT INTO inbox
                SELECT 'hidden-' || n, 'alice', 'message', 'hidden', NULL, 'private',
                       CASE WHEN n <= 60 THEN '001' ELSE '999' END, NULL, NULL
                FROM generate_series(1, 120) AS n;
            INSERT INTO inbox
                SELECT lpad(n::text, 3, '0'), 'alice', 'task_run', NULL, NULL, NULL,
                       '010', NULL, NULL
                FROM generate_series(1, 52) AS n;
            INSERT INTO inbox VALUES
                ('stop-non-task', 'alice', 'stop', NULL, NULL, 'sess', '005', NULL, NULL),
                ('stop', 'alice', 'task_stop', NULL, NULL, 'task', '020', NULL, NULL),
                ('read', 'alice', 'task_stop', NULL, NULL, 'task', '030', '030', '030'),
                ('change', 'alice', 'message', 'shown', 'follow', 'team', '040', '041', NULL),
                ('del', 'alice', 'message', 'deleted', NULL, 'gone', '050', NULL, NULL),
                ('dpriv', 'alice', 'message', 'doc-priv', NULL, 't-doc-priv', '051', NULL, NULL),
                ('down', 'alice', 'message', 'doc-own', NULL, 't-doc-own', '045', NULL, NULL),
                ('narrowed','alice','follow','private-document',NULL,'doc-bob','049',NULL,NULL),
                ('tchg', 'alice', 'follow', 'task-ch', NULL, 'task-1', '046', NULL, NULL),
                ('foreign', 'bob', 'task_stop', NULL, NULL, 'task', '000', NULL, NULL);
            "#,
        )
        .await?;
        db.batch_execute(
            "CREATE TEMP TABLE threads (id text PRIMARY KEY, host_kind text, participants text,
               members text[], host_id text, deleted_at text);
             CREATE TEMP TABLE documents (id text, parent_kind text, scope_kind text, scope_id text, slot text);
             CREATE TEMP TABLE users (id text, owner_user_id text);
             INSERT INTO users VALUES ('owned-bot', 'alice');
             INSERT INTO documents VALUES
                ('doc-bob', NULL, 'user', 'bob', 'ordinary'),
                ('doc-bot', NULL, 'user', 'owned-bot', 'ordinary');
             INSERT INTO threads VALUES
                ('private', 'user', '[\"bob\"]', ARRAY['bob'], 'bob', NULL),
                ('gone', 'team', '[]', ARRAY[]::text[], 'team', '2026'),
                ('t-doc-priv', 'document', '[]', ARRAY[]::text[], 'doc-bob', NULL),
                ('t-doc-own', 'document', '[]', ARRAY[]::text[], 'doc-bot', NULL),
                ('team', 'team', '[]', ARRAY[]::text[], 'team', NULL);",
        )
        .await?;

        let unread = visible(&db, "alice", true).await?;
        assert_eq!(unread.len(), 50);
        assert_eq!(unread[0]["id"], "stop");
        assert_eq!(unread[1]["id"], "stop-non-task");
        assert_eq!(unread[2]["id"], "001");
        assert_eq!(unread[49]["id"], "048");

        let newest = visible(&db, "alice", false).await?;
        assert_eq!(newest.len(), 50);
        assert_eq!(newest[0]["id"], "tchg");
        assert_eq!(newest[1]["id"], "down");
        assert_eq!(
            newest[2],
            serde_json::json!({
                "id": "change", "reason": "message", "followId": "follow", "objectId": "team",
                "createdAt": "040", "seenAt": "041", "readAt": null,
                "change": {
                    "id": "shown", "object": "thread", "objectId": "team", "kind": "message",
                    "actor": "bob", "before": {"old": true}, "after": {"new": true}, "at": "010"
                }
            })
        );
        assert_eq!(newest[3]["id"], "read");
        assert_eq!(newest[4]["change"], Value::Null);
        assert_eq!(newest[5]["id"], "052");
        assert_eq!(newest[49]["id"], "008");
        Ok(())
    }
}
