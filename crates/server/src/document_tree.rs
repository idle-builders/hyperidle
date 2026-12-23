use serde_json::{Value, json};
use tokio_postgres::{Error, Transaction};

fn scope_rank(scope: &str) -> i32 {
    match scope {
        "user" => 2,
        "team" => 1,
        _ => 0,
    }
}

fn problem(code: &str, message: &str, path: &str) -> Value {
    json!({ "code": code, "message": message, "path": path })
}

/// Check a visible document parent while the caller holds the tree lock.
pub async fn check(
    tx: &Transaction<'_>,
    id: &str,
    parent: &str,
    scope: &str,
) -> Result<Option<Value>, Error> {
    let row = tx
        .query_one(
            "WITH RECURSIVE ancestors AS (
             SELECT id, parent_kind, parent_id, scope_kind FROM documents WHERE id = $1
             UNION
             SELECT d.id, d.parent_kind, d.parent_id, d.scope_kind
             FROM documents d JOIN ancestors a ON a.parent_kind = 'document' AND d.id = a.parent_id
         )
         SELECT COALESCE(bool_or(id = $2), false), count(*),
                max(scope_kind) FILTER (WHERE id = $1)
         FROM ancestors",
            &[&parent, &id],
        )
        .await?;
    let parent_scope: Option<&str> = row.get(2);
    let problem = if row.get::<_, bool>(0) {
        problem(
            "cycle",
            "That would put the document inside itself.",
            "parent",
        )
    } else if row.get::<_, i64>(1) >= 32 {
        problem(
            "depth_exceeded",
            "Documents nest 32 deep at most.",
            "parent",
        )
    } else if let Some(parent_scope) = parent_scope {
        if scope_rank(scope) >= scope_rank(parent_scope) {
            return Ok(None);
        }
        problem(
            "scope_too_wide",
            "This document reaches further than the one it would sit under.",
            "parent",
        )
    } else {
        problem(
            "parent_not_found",
            &format!("No document with id '{parent}'."),
            "parent",
        )
    };
    Ok(Some(problem))
}

pub async fn slot(
    tx: &Transaction<'_>,
    kind: &str,
    parent: &str,
    slot: &str,
) -> Result<Option<Value>, Error> {
    if slot == "ordinary" {
        return Ok(None);
    }
    let occupied = tx.query_opt(
        "SELECT 1 FROM documents WHERE parent_kind = $1 AND parent_id = $2 AND slot = $3 LIMIT 1",
        &[&kind, &parent, &slot],
    ).await?.is_some();
    Ok(occupied.then(|| {
        problem(
            "slot_taken",
            &format!("That {slot} place on this {kind} is already taken."),
            "slot",
        )
    }))
}

pub async fn position(
    tx: &Transaction<'_>,
    kind: Option<&str>,
    parent: Option<&str>,
) -> Result<i32, Error> {
    let row = if let Some((kind, parent)) = kind.zip(parent) {
        tx.query_one(
            "SELECT COALESCE(MAX(position) + 1, 0) FROM documents
             WHERE parent_kind = $1 AND parent_id = $2",
            &[&kind, &parent],
        )
        .await?
    } else {
        tx.query_one(
            "SELECT COALESCE(MAX(position) + 1, 0) FROM documents
             WHERE parent_kind IS NULL AND parent_id IS NULL",
            &[],
        )
        .await?
    };
    Ok(row.get(0))
}

/// Narrow wider descendants and return their previous scope for the caller's audits.
pub async fn narrow(
    tx: &Transaction<'_>,
    id: &str,
    scope: &str,
    owner: Option<&str>,
    now: &str,
) -> Result<Vec<Value>, Error> {
    let rows = tx
        .query(
            "WITH RECURSIVE descendants(id) AS (
             SELECT $1::text
             UNION
             SELECT d.id FROM documents d JOIN descendants a ON d.parent_id = a.id
             WHERE d.parent_kind = 'document'
         ), wider AS (
             SELECT d.id, d.scope_kind, d.scope_id FROM documents d JOIN descendants a USING (id)
             WHERE d.id <> $1
               AND (CASE d.scope_kind WHEN 'user' THEN 2 WHEN 'team' THEN 1 ELSE 0 END) < $2
         ), changed AS (
             UPDATE documents d SET scope_kind = $3, scope_id = $4, updated_at = $5,
                                    version = d.version + 1
             FROM wider w WHERE d.id = w.id
             RETURNING w.id, w.scope_kind, w.scope_id
         )
         SELECT id, scope_kind, scope_id FROM changed ORDER BY id",
            &[&id, &scope_rank(scope), &scope, &owner, &now],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| {
            json!({
                "id": row.get::<_, &str>(0),
                "scopeKind": row.get::<_, &str>(1),
                "scopeId": row.get::<_, Option<&str>>(2),
            })
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio_postgres::NoTls;

    #[tokio::test]
    async fn postgres_document_tree() {
        let Ok(dsn) = std::env::var("HYPERIDLE_TEST_PG") else {
            return;
        };
        let (mut client, connection) = tokio_postgres::connect(&dsn, NoTls).await.unwrap();
        tokio::spawn(async move { connection.await.unwrap() });
        let tx = client.transaction().await.unwrap();
        tx.batch_execute(
            "
            CREATE TEMP TABLE documents (
                id text PRIMARY KEY, parent_kind text, parent_id text,
                scope_kind text NOT NULL, scope_id text, slot text NOT NULL DEFAULT 'ordinary',
                position integer NOT NULL DEFAULT 0, version integer NOT NULL DEFAULT 1,
                updated_at text NOT NULL DEFAULT 'before'
            ) ON COMMIT DROP;
            INSERT INTO documents (id, parent_kind, parent_id, scope_kind, scope_id, slot, position)
            VALUES ('root', NULL, NULL, 'team', 'team-id', 'ordinary', 3),
                   ('branch', 'document', 'root', 'user', 'existing', 'skill', 7),
                   ('leaf', 'document', 'branch', 'team', 'team-id', 'ordinary', 0),
                   ('other', 'task', 'root', 'factory', NULL, 'skill', 99);
            INSERT INTO documents (id, parent_kind, parent_id, scope_kind)
            SELECT 'd' || n, CASE WHEN n > 1 THEN 'document' END,
                   CASE WHEN n > 1 THEN 'd' || (n - 1) END, 'team'
            FROM generate_series(1, 32) AS n;
        ",
        )
        .await
        .unwrap();

        assert_eq!(check(&tx, "new", "root", "team").await.unwrap(), None);
        let problem = check(&tx, "new", "root", "factory").await.unwrap().unwrap();
        assert_eq!(problem["code"], "scope_too_wide");
        assert_eq!(problem["path"], "parent");
        assert_eq!(
            check(&tx, "d1", "d32", "factory").await.unwrap().unwrap()["code"],
            "cycle"
        );
        assert_eq!(
            check(&tx, "new", "d32", "team").await.unwrap().unwrap()["code"],
            "depth_exceeded"
        );
        assert_eq!(check(&tx, "new", "d31", "team").await.unwrap(), None);
        assert_eq!(
            slot(&tx, "document", "root", "ordinary").await.unwrap(),
            None
        );
        assert_eq!(
            slot(&tx, "document", "branch", "skill").await.unwrap(),
            None
        );
        let problem = slot(&tx, "document", "root", "skill")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(problem["code"], "slot_taken");
        assert_eq!(problem["path"], "slot");
        assert_eq!(
            position(&tx, Some("document"), Some("root")).await.unwrap(),
            8
        );
        assert_eq!(
            position(&tx, Some("task"), Some("root")).await.unwrap(),
            100
        );
        assert_eq!(position(&tx, Some("document"), None).await.unwrap(), 4);
        assert_eq!(
            position(&tx, Some("document"), Some("leaf")).await.unwrap(),
            0
        );

        assert_eq!(
            narrow(&tx, "root", "user", Some("new-owner"), "after")
                .await
                .unwrap(),
            vec![json!({"id":"leaf","scopeKind":"team","scopeId":"team-id"})]
        );
        assert!(
            narrow(&tx, "root", "user", None, "retry")
                .await
                .unwrap()
                .is_empty()
        );
        let rows = tx
            .query(
                "SELECT id, scope_kind, scope_id, version, updated_at FROM documents
                             WHERE id IN ('root', 'branch', 'leaf', 'other') ORDER BY id",
                &[],
            )
            .await
            .unwrap();
        let actual: Vec<_> = rows
            .iter()
            .map(|row| {
                (
                    row.get::<_, &str>(0),
                    row.get::<_, &str>(1),
                    row.get::<_, Option<&str>>(2),
                    row.get::<_, i32>(3),
                    row.get::<_, &str>(4),
                )
            })
            .collect();
        assert_eq!(
            actual,
            vec![
                ("branch", "user", Some("existing"), 1, "before"),
                ("leaf", "user", Some("new-owner"), 2, "after"),
                ("other", "factory", None, 1, "before"),
                ("root", "team", Some("team-id"), 1, "before"),
            ]
        );
        tx.rollback().await.unwrap();
    }
}
