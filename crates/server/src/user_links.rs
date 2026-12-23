use serde_json::{Value, json};
use tokio_postgres::{Error, Transaction};

const PERSON_REASONS: [&str; 4] = [
    "review.raised_for_me",
    "mention.of_me",
    "started.done_or_stuck",
    "followed.changed",
];

fn items(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn ids(value: &Value) -> Vec<&str> {
    items(value).iter().filter_map(Value::as_str).collect()
}

/// Check link references in action order after input and actor validation.
pub async fn validate(
    tx: &Transaction<'_>,
    id: &str,
    input: &Value,
) -> Result<Option<Value>, Error> {
    let follows_change = items(&input["follows"]["change"]);
    let follows_remove = ids(&input["follows"]["remove"]);
    for edge in items(&input["edges"]["add"]) {
        if edge["mechanism"].as_str() != Some("direct") {
            continue;
        }
        let target = edge["target"].as_str().unwrap_or_default();
        if tx
            .query_opt("SELECT 1 FROM users WHERE id = $1", &[&target])
            .await?
            .is_none()
        {
            return Ok(Some(json!({
                "code": "unknown_user",
                "message": format!("No user with id '{target}'."),
                "path": "edges",
            })));
        }
    }

    if input.get("id").is_none() {
        return Ok(None);
    }

    for edge_id in ids(&input["edges"]["remove"]) {
        if tx
            .query_opt(
                "SELECT 1 FROM org_edges WHERE from_user_id = $1 AND id = $2",
                &[&id, &edge_id],
            )
            .await?
            .is_none()
        {
            return Ok(Some(json!({
                "code": "unknown_edge",
                "message": format!("No edge '{edge_id}' on this user."),
                "path": "edges",
            })));
        }
    }

    let changes = follows_change
        .iter()
        .filter_map(|change| change["id"].as_str());
    for follow_id in changes.chain(follows_remove) {
        if tx
            .query_opt(
                "SELECT 1 FROM follows WHERE user_id = $1 AND id = $2",
                &[&id, &follow_id],
            )
            .await?
            .is_none()
        {
            return Ok(Some(json!({
                "code": "unknown_follow",
                "message": format!("No follow '{follow_id}' on this user."),
                "path": "follows",
            })));
        }
    }
    Ok(None)
}

/// Apply links for a validated edit or for a newly inserted user.
pub async fn apply(tx: &Transaction<'_>, id: &str, input: &Value, now: &str) -> Result<(), Error> {
    let creating = input.get("id").is_none();
    for edge in items(&input["edges"]["add"]) {
        let mechanism = edge["mechanism"].as_str();
        let target = edge["target"].as_str();
        tx.execute(
            "INSERT INTO org_edges (id, from_user_id, mechanism, target, created_at)
             VALUES (gen_random_uuid()::text, $1, $2, $3, $4)
             ON CONFLICT (from_user_id, mechanism, target) DO NOTHING",
            &[&id, &mechanism, &target, &now],
        )
        .await?;
    }
    if !creating {
        let removed = ids(&input["edges"]["remove"]);
        if !removed.is_empty() {
            tx.execute(
                "DELETE FROM org_edges WHERE from_user_id = $1 AND id = ANY($2)",
                &[&id, &removed],
            )
            .await?;
        }
    }

    let given = items(&input["follows"]["add"]);
    let defaults = PERSON_REASONS
        .into_iter()
        .filter(|event| {
            creating
                && input["kind"].as_str() == Some("human")
                && !given
                    .iter()
                    .any(|follow| follow["event"].as_str() == Some(*event))
        })
        .map(|event| (event, None, false));
    let explicit = given.iter().map(|follow| {
        (
            follow["event"].as_str().unwrap_or_default(),
            follow["objectId"].as_str(),
            follow["paused"].as_bool().unwrap_or(false),
        )
    });
    for (event, object_id, paused) in defaults.chain(explicit) {
        tx.execute(
            "INSERT INTO follows (id, user_id, event, object_id, paused, created_at, updated_at)
             VALUES (gen_random_uuid()::text, $1, $2, $3, $4, $5, $5)",
            &[&id, &event, &object_id, &paused, &now],
        )
        .await?;
    }
    if creating {
        return Ok(());
    }

    for change in items(&input["follows"]["change"]) {
        let follow_id = change["id"].as_str();
        let paused = change["paused"].as_bool();
        tx.execute(
            "UPDATE follows SET paused = COALESCE($3, paused), updated_at = $4
             WHERE user_id = $1 AND id = $2",
            &[&id, &follow_id, &paused, &now],
        )
        .await?;
    }
    let removed = ids(&input["follows"]["remove"]);
    if !removed.is_empty() {
        tx.execute(
            "DELETE FROM follows WHERE user_id = $1 AND id = ANY($2)",
            &[&id, &removed],
        )
        .await?;
    }

    let seen = &input["inbox"]["seen"];
    if seen.as_str() == Some("all") {
        tx.execute(
            "UPDATE inbox SET seen_at = $2 WHERE user_id = $1 AND seen_at IS NULL",
            &[&id, &now],
        )
        .await?;
    } else {
        let seen_ids = ids(seen);
        if !seen_ids.is_empty() {
            tx.execute(
                "UPDATE inbox SET seen_at = $2 WHERE user_id = $1 AND id = ANY($3)",
                &[&id, &now, &seen_ids],
            )
            .await?;
        }
    }
    let read_ids = ids(&input["inbox"]["read"]);
    if !read_ids.is_empty() {
        tx.execute(
            "UPDATE inbox SET seen_at = $2, read_at = $2 WHERE user_id = $1 AND id = ANY($3)",
            &[&id, &now, &read_ids],
        )
        .await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{apply, validate};
    use serde_json::{Value, json};
    use tokio_postgres::NoTls;

    async fn setup() -> tokio_postgres::Client {
        let cfg = std::env::var("HYPERIDLE_TEST_PG").unwrap();
        let (db, conn) = tokio_postgres::connect(&cfg, NoTls).await.unwrap();
        tokio::spawn(conn);
        db.batch_execute(
            "CREATE TEMP TABLE users (id text PRIMARY KEY, kind text NOT NULL);
             CREATE TEMP TABLE org_edges (
                 id text PRIMARY KEY,
                 from_user_id text NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                 mechanism text NOT NULL,
                 target text NOT NULL,
                 created_at text NOT NULL
             );
             CREATE UNIQUE INDEX org_edges_unique ON org_edges (from_user_id, mechanism, target);
             CREATE TEMP TABLE follows (
                 id text PRIMARY KEY,
                 user_id text NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                 event text NOT NULL,
                 object_id text,
                 paused boolean NOT NULL DEFAULT false,
                 created_at text NOT NULL,
                 updated_at text NOT NULL,
                 CHECK (event IN (
                     'task.created','task.changed','thread.created','thread.message',
                     'thread.changed','document.created','document.changed','user.created',
                     'user.changed','review.raised_for_me','mention.of_me',
                     'started.done_or_stuck','followed.changed'
                 )),
                 CHECK (object_id IS NULL OR event NOT IN (
                     'review.raised_for_me','mention.of_me',
                     'started.done_or_stuck','followed.changed'
                 ))
             );
             CREATE TEMP TABLE inbox (
                 id text PRIMARY KEY,
                 user_id text NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                 reason text NOT NULL,
                 key text NOT NULL,
                 seen_at text,
                 read_at text,
                 created_at text NOT NULL
             );
             INSERT INTO users VALUES ('ada', 'human'), ('bo', 'human'), ('bot', 'ai');
             INSERT INTO org_edges VALUES ('e-bo', 'bo', 'direct', 'ada', 't0');
             INSERT INTO follows VALUES ('f-bo', 'bo', 'task.changed', NULL, false, 't0', 't0');
             INSERT INTO inbox VALUES
                 ('i-unseen', 'ada', 'follow', 'k1', NULL, NULL, 't0'),
                 ('i-seen', 'ada', 'follow', 'k2', 't0', NULL, 't0'),
                 ('i-read', 'ada', 'follow', 'k3', NULL, NULL, 't0'),
                 ('i-bo', 'bo', 'follow', 'k4', NULL, NULL, 't0');",
        )
        .await
        .unwrap();
        db
    }

    fn code(problem: Option<Value>) -> Option<String> {
        problem.and_then(|v| v["code"].as_str().map(str::to_owned))
    }

    #[tokio::test]
    #[ignore = "requires HYPERIDLE_TEST_PG"]
    async fn links_create_edit_permissions_and_rollback() {
        let mut db = setup().await;
        let tx = db.transaction().await.unwrap();

        // Reference checks on create & edit.
        assert_eq!(
            code(
                validate(
                    &tx,
                    "ada",
                    &json!({"kind": "human", "edges": {"add": [{"mechanism": "direct", "target": "ghost"}]}})
                )
                .await
                .unwrap()
            )
            .as_deref(),
            Some("unknown_user")
        );
        assert_eq!(
            validate(
                &tx,
                "ada",
                &json!({"kind": "human", "edges": {"add": [{"mechanism": "discipline", "target": "design"}, {"mechanism": "team", "target": "t1"}]}})
            )
            .await
            .unwrap(),
            None
        );
        assert_eq!(
            code(
                validate(
                    &tx,
                    "ada",
                    &json!({"id": "ada", "edges": {"remove": ["e-bo"]}})
                )
                .await
                .unwrap()
            )
            .as_deref(),
            Some("unknown_edge")
        );
        assert_eq!(
            code(
                validate(
                    &tx,
                    "ada",
                    &json!({"id": "ada", "follows": {"change": [{"id": "f-bo", "paused": true}]}})
                )
                .await
                .unwrap()
            )
            .as_deref(),
            Some("unknown_follow")
        );
        assert_eq!(
            code(
                validate(
                    &tx,
                    "ada",
                    &json!({"id": "ada", "follows": {"remove": ["f-bo"]}})
                )
                .await
                .unwrap()
            )
            .as_deref(),
            Some("unknown_follow")
        );

        // Create human: 4 default reasons (with override preserved) + explicit follow + deduped edge.
        apply(
            &tx,
            "ada",
            &json!({
                "kind": "human",
                "edges": {
                    "add": [
                        {"mechanism": "direct", "target": "bo"},
                        {"mechanism": "direct", "target": "bo"},
                        {"mechanism": "discipline", "target": "design"}
                    ],
                    "remove": ["e-bo"]
                },
                "follows": {
                    "add": [
                        {"event": "mention.of_me", "paused": true},
                        {"event": "task.changed", "objectId": "task-1"}
                    ],
                    "remove": ["f-bo"]
                },
                "inbox": {"seen": "all", "read": ["i-read"]}
            }),
            "t1",
        )
        .await
        .unwrap();
        let edge_count: i64 = tx
            .query_one(
                "SELECT count(*) FROM org_edges WHERE from_user_id = 'ada'",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(edge_count, 2);
        let follows: Vec<(String, Option<String>, bool)> = tx
            .query(
                "SELECT event, object_id, paused FROM follows WHERE user_id = 'ada' ORDER BY event",
                &[],
            )
            .await
            .unwrap()
            .into_iter()
            .map(|r| (r.get(0), r.get(1), r.get(2)))
            .collect();
        assert_eq!(
            follows,
            vec![
                ("followed.changed".into(), None, false),
                ("mention.of_me".into(), None, true),
                ("review.raised_for_me".into(), None, false),
                ("started.done_or_stuck".into(), None, false),
                ("task.changed".into(), Some("task-1".into()), false),
            ]
        );
        // Create ignores inbox updates.
        let unseen: Option<String> = tx
            .query_one("SELECT seen_at FROM inbox WHERE id = 'i-unseen'", &[])
            .await
            .unwrap()
            .get(0);
        assert_eq!(unseen, None);

        // Edit: change (both paused & omitted paused), remove follow & edge, inbox seen/read scoping.
        let edge_id: String = tx
            .query_one(
                "SELECT id FROM org_edges WHERE from_user_id = 'ada' AND mechanism = 'direct'",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        let mention_id: String = tx
            .query_one(
                "SELECT id FROM follows WHERE user_id = 'ada' AND event = 'mention.of_me'",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        let task_follow_id: String = tx
            .query_one(
                "SELECT id FROM follows WHERE user_id = 'ada' AND event = 'task.changed'",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        let edit_in = json!({
            "id": "ada",
            "edges": {"remove": [edge_id]},
            "follows": {
                "change": [{"id": mention_id}, {"id": task_follow_id, "paused": true}],
                "remove": [task_follow_id]
            },
            "inbox": {"seen": "all", "read": ["i-read", "i-bo"]}
        });
        assert_eq!(validate(&tx, "ada", &edit_in).await.unwrap(), None);
        apply(&tx, "ada", &edit_in, "t2").await.unwrap();

        let row = tx
            .query_one(
                "SELECT paused, updated_at FROM follows WHERE id = $1",
                &[&mention_id],
            )
            .await
            .unwrap();
        assert_eq!(
            (row.get::<_, bool>(0), row.get::<_, String>(1)),
            (true, "t2".into())
        );
        let remaining_follows: i64 = tx
            .query_one("SELECT count(*) FROM follows WHERE user_id = 'ada'", &[])
            .await
            .unwrap()
            .get(0);
        assert_eq!(remaining_follows, 4);
        let remaining_edges: i64 = tx
            .query_one(
                "SELECT count(*) FROM org_edges WHERE from_user_id = 'ada'",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(remaining_edges, 1);

        // Inbox: seen="all" skips already-seen, read stamps both seen_at & read_at, never touches bo.
        let inbox_rows: Vec<(String, Option<String>, Option<String>)> = tx
            .query("SELECT id, seen_at, read_at FROM inbox ORDER BY id", &[])
            .await
            .unwrap()
            .into_iter()
            .map(|r| (r.get(0), r.get(1), r.get(2)))
            .collect();
        assert_eq!(
            inbox_rows,
            vec![
                ("i-bo".into(), None, None),
                ("i-read".into(), Some("t2".into()), Some("t2".into())),
                ("i-seen".into(), Some("t0".into()), None),
                ("i-unseen".into(), Some("t2".into()), None),
            ]
        );
        // Specific seen list updates targeted row and ignores other user's id.
        apply(
            &tx,
            "ada",
            &json!({"id": "ada", "inbox": {"seen": ["i-seen", "i-bo"]}}),
            "t3",
        )
        .await
        .unwrap();
        let seen_t3: Option<String> = tx
            .query_one("SELECT seen_at FROM inbox WHERE id = 'i-seen'", &[])
            .await
            .unwrap()
            .get(0);
        let bo_seen: Option<String> = tx
            .query_one("SELECT seen_at FROM inbox WHERE id = 'i-bo'", &[])
            .await
            .unwrap()
            .get(0);
        assert_eq!((seen_t3.as_deref(), bo_seen.as_deref()), (Some("t3"), None));
        tx.commit().await.unwrap();

        // Rollback discards all writes atomically.
        let tx = db.transaction().await.unwrap();
        apply(
            &tx,
            "ada",
            &json!({
                "id": "ada",
                "edges": {"add": [{"mechanism": "team", "target": "t-rb"}]},
                "follows": {"add": [{"event": "user.changed"}]},
                "inbox": {"read": ["i-unseen"]}
            }),
            "t4",
        )
        .await
        .unwrap();
        tx.rollback().await.unwrap();
        let post_rb: (i64, i64, Option<String>) = (
            db.query_one("SELECT count(*) FROM org_edges WHERE target = 't-rb'", &[])
                .await
                .unwrap()
                .get(0),
            db.query_one(
                "SELECT count(*) FROM follows WHERE user_id = 'ada' AND event = 'user.changed'",
                &[],
            )
            .await
            .unwrap()
            .get(0),
            db.query_one("SELECT read_at FROM inbox WHERE id = 'i-unseen'", &[])
                .await
                .unwrap()
                .get(0),
        );
        assert_eq!(post_rb, (0, 0, None));
    }
}
