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

/// What [`of_everyone`] learned about a conversation id without knowing who asks.
pub(crate) enum Shared {
    /// Absent or deleted.
    Missing,
    /// Hosted by a document: visibility depends on the viewer.
    Document,
    /// Non-document conversation row that [`readable`] can judge for every viewer.
    Row(Row),
}

/// The conversation as [`COLUMNS`] has it, unless a document hosts it: then its row judges
/// everybody.
pub(crate) async fn of_everyone(
    db: &tokio_postgres::Client,
    thread: &str,
) -> Result<Shared, Error> {
    if thread.is_empty() {
        return Ok(Shared::Missing);
    }
    let sql = format!(
        "SELECT {COLUMNS} FROM threads t {DOCUMENT}
         WHERE t.id=$2 AND t.deleted_at IS NULL"
    );
    let Some(row) = db.query_opt(&sql, &[&"", &thread]).await? else {
        return Ok(Shared::Missing);
    };
    if row.try_get::<_, &str>("host_kind")? == "document" {
        return Ok(Shared::Document);
    }
    Ok(Shared::Row(row))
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Deterministic PRNG (xorshift64*) for fixed-seed differential fuzzing.
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
        }
        fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
            &items[(self.next() as usize) % items.len()]
        }
    }

    #[tokio::test]
    #[ignore = "requires disposable PostgreSQL"]
    async fn of_everyone_matches_topic_across_generated_rows() {
        let (db, driver) = tokio_postgres::connect(
            &std::env::var("HYPERIDLE_TEST_PG").unwrap(),
            tokio_postgres::NoTls,
        )
        .await
        .unwrap();
        tokio::spawn(driver);
        db.batch_execute(
            "CREATE TEMP TABLE users (id text PRIMARY KEY, owner_user_id text);
             CREATE TEMP TABLE documents (
                 id text PRIMARY KEY, parent_kind text, scope_kind text NOT NULL,
                 scope_id text, slot text NOT NULL
             );
             CREATE TEMP TABLE threads (
                 id text PRIMARY KEY, host_kind text NOT NULL, host_id text NOT NULL,
                 participants text NOT NULL, deleted_at text
             );
             INSERT INTO users VALUES
                 ('ada', NULL), ('ben', NULL), ('cal', NULL),
                 ('bot', 'ada'), ('system:propagation', NULL);",
        )
        .await
        .unwrap();

        let mut rng = Rng(0x5EED_2026_1230);
        let parent_kinds: [Option<&str>; 4] =
            [None, Some("task"), Some("thread"), Some("document")];
        let scope_kinds = ["team", "user", "agent", "other"];
        let scope_ids: [Option<&str>; 6] = [
            None,
            Some("ada"),
            Some("ben"),
            Some("bot"),
            Some("team1"),
            Some(""),
        ];
        let slots = ["ordinary", "rule", "agent_file", "profile"];
        for i in 0..80 {
            let id = format!("doc_{i}");
            let pk = *rng.pick(&parent_kinds);
            let sk = *rng.pick(&scope_kinds);
            let sid = *rng.pick(&scope_ids);
            let sl = *rng.pick(&slots);
            db.execute(
                "INSERT INTO documents VALUES ($1,$2,$3,$4,$5)",
                &[&id, &pk, &sk, &sid, &sl],
            )
            .await
            .unwrap();
        }

        let host_kinds = [
            "team", "factory", "user", "agent", "document", "", "unknown",
        ];
        let part_pool = [
            "[]",
            r#"["ada"]"#,
            r#"["ada","ben"]"#,
            r#"["bot"]"#,
            r#"["ada",""]"#,
            r#"[""]"#,
            r#"["system:propagation"]"#,
            "not-json",
            "123",
            "{}",
        ];
        let deleted_pool: [Option<&str>; 2] = [None, Some("2025-01-01")];
        let mut thread_ids = vec![String::new(), "missing_thread".into()];
        // Include an empty-id thread row to test `thread:`!
        db.execute(
            "INSERT INTO threads VALUES ('','team','team1','[\"ada\"]',NULL)",
            &[],
        )
        .await
        .unwrap();
        for i in 0..250 {
            let id = format!("th_{i}");
            let hk = *rng.pick(&host_kinds);
            let hid = if hk == "document" && rng.next() % 5 != 0 {
                format!("doc_{}", rng.next() % 80)
            } else {
                format!("host_{}", rng.next() % 10)
            };
            let parts = *rng.pick(&part_pool);
            let del = *rng.pick(&deleted_pool);
            db.execute(
                "INSERT INTO threads VALUES ($1,$2,$3,$4,$5)",
                &[&id, &hk, &hid, &parts, &del],
            )
            .await
            .unwrap();
            thread_ids.push(id);
        }

        let actors = [
            "",
            "ada",
            "ben",
            "cal",
            "bot",
            "system:propagation",
            "stranger",
        ];
        let mut checked = 0usize;
        let mut mismatches = Vec::new();
        for tid in &thread_ids {
            let topic_str = format!("thread:{tid}");
            let shared = of_everyone(&db, tid).await.unwrap();
            for &actor in &actors {
                let via_shared = match &shared {
                    Shared::Row(row) => readable(row, actor, true).unwrap(),
                    Shared::Missing => false,
                    Shared::Document => topic(&db, actor, &topic_str).await.unwrap(),
                };
                let via_topic = topic(&db, actor, &topic_str).await.unwrap();
                checked += 1;
                if via_shared != via_topic {
                    mismatches.push((tid.clone(), actor.to_owned(), via_shared, via_topic));
                }
            }
        }
        assert!(
            mismatches.is_empty(),
            "of_everyone diverged from visibility::topic in {} of {checked} cases: {mismatches:?}",
            mismatches.len()
        );
    }
}
