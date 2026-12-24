use std::collections::HashSet;

use serde_json::Value;
use tokio_postgres::Client;

pub(super) const PROJECTION: &str = "json_build_object(
            'id', id, 'agentId', agent_id, 'taskId', task_id, 'threadId', thread_id,
            'state', state, 'outcome', outcome, 'attempt', attempt,
            'failureReason', failure_reason, 'handoverNotes', handover_notes,
            'queuedAt', queued_at, 'startedAt', started_at, 'endedAt', ended_at
         )::text";

pub struct Search {
    pub task_id: Option<String>,
    pub thread_id: Option<String>,
    pub agent_id: Option<String>,
    pub state: Option<String>,
    pub with_handover_notes: bool,
    pub limit: usize,
}

pub async fn search(
    db: &Client,
    actor: &str,
    input: Search,
) -> Result<Vec<Value>, tokio_postgres::Error> {
    const BATCH_SIZE: i64 = 50;
    let mut sessions = Vec::new();
    if input.limit == 0 || actor.is_empty() {
        return Ok(sessions);
    }
    if let Some(thread_id) = &input.thread_id {
        let visible =
            crate::visibility::threads(db, actor, std::slice::from_ref(thread_id)).await?;
        if !visible.contains(thread_id) {
            return Ok(sessions);
        }
    }

    let query = db
        .prepare(&format!(
            "SELECT thread_id, {PROJECTION}
         FROM agent_sessions
         WHERE ($1::text IS NULL OR task_id = $1)
           AND ($2::text IS NULL OR thread_id = $2)
           AND ($3::text IS NULL OR agent_id = $3)
           AND ($4::text IS NULL OR state = $4)
           AND (NOT $5::boolean OR
                (state = 'ended' AND ended_at IS NOT NULL AND handover_notes IS NOT NULL))
         ORDER BY CASE WHEN $5 THEN ended_at ELSE queued_at END DESC NULLS LAST, id DESC
         LIMIT $6 OFFSET $7"
        ))
        .await?;

    let page_size = if input.thread_id.is_some() {
        i64::try_from(input.limit).unwrap_or(i64::MAX)
    } else {
        BATCH_SIZE
    };
    let page_len = usize::try_from(page_size).unwrap_or(usize::MAX);
    let mut offset = 0_i64;
    while sessions.len() < input.limit {
        let rows = db
            .query(
                &query,
                &[
                    &input.task_id,
                    &input.thread_id,
                    &input.agent_id,
                    &input.state,
                    &input.with_handover_notes,
                    &page_size,
                    &offset,
                ],
            )
            .await?;
        let mut id_set = HashSet::new();
        if input.thread_id.is_none() {
            for row in &rows {
                if let Some(id) = row.try_get::<_, Option<String>>(0)? {
                    id_set.insert(id);
                }
            }
        }
        let ids: Vec<String> = id_set.into_iter().collect();
        let visible = if ids.is_empty() {
            HashSet::new()
        } else {
            crate::visibility::threads(db, actor, &ids).await?
        };
        let count = rows.len();
        for row in rows {
            let thread_id: Option<&str> = row.try_get(0)?;
            if input.thread_id.is_some() || thread_id.is_none_or(|id| visible.contains(id)) {
                let payload: &str = row.try_get(1)?;
                sessions.push(serde_json::from_str(payload).expect("Postgres produced valid JSON"));
                if sessions.len() == input.limit {
                    break;
                }
            }
        }
        if count < page_len {
            break;
        }
        offset += page_size;
    }
    Ok(sessions)
}

pub(super) async fn stop_agents(
    tx: &tokio_postgres::Transaction<'_>,
    ids: &[String],
    at: &str,
) -> Result<Vec<String>, tokio_postgres::Error> {
    let mut topics = Vec::new();
    let ended = tx.query(
        "UPDATE agent_sessions SET state='ended',outcome='stopped',ended_at=$2
        WHERE agent_id=ANY($1) AND state IN ('queued','running') RETURNING task_id,thread_id,agent_id",
        &[&ids,&at],
    ).await?;
    for row in &ended {
        if let Some(task) = row.get::<_, Option<String>>(0).filter(|s| !s.is_empty()) {
            tx.execute(
                "UPDATE task_dispatch_attempts SET status='cancelled',updated_at=$3
                 WHERE task_id=$1 AND agent_id=$2 AND status IN ('requested','running')",
                &[&task, &row.get::<_, String>(2), &at],
            )
            .await?;
        }
    }
    if !ended.is_empty() {
        topics.push("sessions:running".into());
    }
    for row in ended {
        for (i, kind) in [(0, "task"), (1, "thread")] {
            if let Some(id) = row.get::<_, Option<String>>(i).filter(|s| !s.is_empty()) {
                topics.push(format!("{kind}:{id}"));
            }
        }
    }
    topics.sort_unstable();
    topics.dedup();
    Ok(topics)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tokio_postgres::NoTls;

    #[tokio::test]
    #[ignore = "requires HYPERIDLE_TEST_PG"]
    async fn searches_visible_sessions_in_order_with_typescript_filters_and_projection() {
        let (db, connection) =
            tokio_postgres::connect(&std::env::var("HYPERIDLE_TEST_PG").unwrap(), NoTls)
                .await
                .unwrap();
        tokio::spawn(async move { connection.await.unwrap() });
        db.batch_execute(
            "CREATE TEMP TABLE users(id text,owner_user_id text);
            CREATE TEMP TABLE documents(id text,parent_kind text,scope_kind text,scope_id text,slot text);
            CREATE TEMP TABLE threads(id text,host_kind text,host_id text,participants text,deleted_at text);
            CREATE TEMP TABLE agent_sessions (
                id text PRIMARY KEY, agent_id text NOT NULL, task_id text, thread_id text,
                state text NOT NULL, outcome text, attempt integer NOT NULL DEFAULT 1,
                failure_reason text, handover_notes text, queued_at text,
                started_at text, ended_at text, received_report_ids text[]
            );
            SET search_path = pg_temp;
            INSERT INTO documents VALUES ('pub-doc', NULL, 'factory', NULL, 'ordinary');
            INSERT INTO threads VALUES
                ('pub-doc-thread', 'document', 'pub-doc', '[]', NULL),
                ('team-thread', 'team', 't1', '[]', NULL),
                ('big-thread', 'team', 't1', '[]', NULL);
            INSERT INTO agent_sessions (id, agent_id, task_id, thread_id, state, queued_at)
            SELECT 'hidden-' || n, 'agent', 'task', 'hidden', 'running', '9'
            FROM generate_series(1, 51) n;
            INSERT INTO agent_sessions
                (id, agent_id, task_id, state, queued_at, ended_at, handover_notes)
            VALUES ('a', 'agent', 'task', 'ended', '2', '4', 'notes'),
                   ('b', 'agent', 'task', 'ended', '2', '3', 'notes'),
                   ('c', 'agent', 'task', 'ended', NULL, '5', NULL),
                   ('d', 'agent', 'task', 'running', NULL, '6', 'notes'),
                   ('e', 'other', 'task', 'ended', '8', '8', 'notes'),
                   ('f', 'agent', 'other', 'ended', '8', '8', 'notes'),
                   ('g', 'agent', 'task', 'ended', NULL, NULL, 'notes'),
                   ('h', 'agent', 'task', 'ended', '1', '5', '');
            INSERT INTO agent_sessions (id, agent_id, task_id, thread_id, state, queued_at)
            VALUES ('s-doc', 'sys', 'sys-t', 'pub-doc-thread', 'running', '2'),
                   ('s-team', 'sys', 'sys-t', 'team-thread', 'running', '1');
            INSERT INTO agent_sessions (id, agent_id, task_id, thread_id, state, queued_at)
            SELECT 'big-' || lpad(n::text, 2, '0'), 'big-a', 'big-t', 'big-thread', 'ended', '5'
            FROM generate_series(1, 60) n;",
        )
        .await
        .unwrap();

        let input = || Search {
            task_id: Some("task".into()),
            thread_id: None,
            agent_id: Some("agent".into()),
            state: None,
            with_handover_notes: false,
            limit: 1,
        };
        let rows = search(&db, "actor", input()).await.unwrap();
        assert_eq!(
            rows,
            vec![json!({
                "id": "b", "agentId": "agent", "taskId": "task", "threadId": null,
                "state": "ended", "outcome": null, "attempt": 1, "failureReason": null,
                "handoverNotes": "notes", "queuedAt": "2", "startedAt": null, "endedAt": "3"
            })]
        );
        // Empty-string handover notes are non-null and ordered by ended_at DESC before limit.
        let handover = search(
            &db,
            "actor",
            Search {
                with_handover_notes: true,
                limit: 2,
                ..input()
            },
        )
        .await
        .unwrap();
        assert_eq!(
            (
                handover[0]["id"].as_str(),
                handover[0]["handoverNotes"].as_str(),
                handover[1]["id"].as_str()
            ),
            (Some("h"), Some(""), Some("a"))
        );

        // system:propagation cannot read document-hosted threads even for public docs, but can read team threads.
        let sys_rows = search(
            &db,
            "system:propagation",
            Search {
                task_id: Some("sys-t".into()),
                agent_id: Some("sys".into()),
                limit: 10,
                ..input()
            },
        )
        .await
        .unwrap();
        assert_eq!(sys_rows.len(), 1);
        assert_eq!(sys_rows[0]["id"], "s-team");

        // Empty actor (NOBODY) sees no sessions, including threadless rows.
        assert!(search(&db, "", input()).await.unwrap().is_empty());

        let big = search(
            &db,
            "actor",
            Search {
                task_id: None,
                thread_id: Some("big-thread".into()),
                agent_id: None,
                state: None,
                with_handover_notes: false,
                limit: 100,
            },
        )
        .await
        .unwrap();
        assert_eq!(big.len(), 60);
        for filtered in [
            Search {
                with_handover_notes: true,
                state: Some("running".into()),
                ..input()
            },
            Search {
                thread_id: Some("hidden".into()),
                ..input()
            },
            Search {
                task_id: Some(String::new()),
                agent_id: None,
                ..input()
            },
            Search {
                task_id: None,
                thread_id: Some(String::new()),
                agent_id: None,
                ..input()
            },
            Search {
                task_id: None,
                agent_id: Some(String::new()),
                ..input()
            },
        ] {
            assert!(search(&db, "actor", filtered).await.unwrap().is_empty());
        }
    }
}
