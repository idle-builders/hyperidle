use hyperidle_pg::{Client, Error};

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Inserted { agent: String, inbox_id: String },
    Unchanged,
    MissingSession,
    MissingAgent,
    Forbidden,
}

pub async fn request(db: &Client, actor: &str, id: &str, now: &str) -> Result<Outcome, Error> {
    // The row lock orders this request against updates that end the session.
    let row = db
        .query_one(
            "WITH session AS MATERIALIZED (
                 SELECT id, agent_id, state FROM agent_sessions WHERE id = $2 FOR UPDATE
             ), decision AS MATERIALIZED (
                 SELECT s.id, s.agent_id,
                     CASE
                         WHEN s.id IS NULL THEN 'missing_session'
                         WHEN s.state = 'ended' THEN 'unchanged'
                         WHEN agent.id IS NULL THEN 'missing_agent'
                         WHEN agent.owner_user_id = $1 OR EXISTS (
                             SELECT 1 FROM user_teams AS agent_team
                             JOIN user_teams AS actor_team USING (team_id)
                             WHERE agent_team.user_id = agent.id AND actor_team.user_id = $1
                         ) THEN 'allowed'
                         ELSE 'forbidden'
                     END AS status
                 FROM (VALUES (1)) AS seed(n)
                 LEFT JOIN session AS s ON true
                 LEFT JOIN users AS agent ON agent.id = s.agent_id AND agent.kind = 'ai'
             ), inserted AS (
                 INSERT INTO inbox (id, user_id, reason, key, object_id, created_at)
                 SELECT gen_random_uuid()::text, agent_id, 'stop', 'stop-session:' || id, id, $3
                 FROM decision WHERE status = 'allowed'
                 ON CONFLICT (user_id, key) DO NOTHING
                 RETURNING id
             )
             SELECT status, agent_id, inserted.id AS inbox_id,
                 -- Told to the agent's runner with the row, at every copy of the server.
                 CASE WHEN inserted.id IS NOT NULL THEN pg_notify(
                     'hyperidle_' || quote_ident(current_schema())::regnamespace::oid,
                     json_build_array('user:' || agent_id, NULL, 0)::text) END
             FROM decision LEFT JOIN inserted ON true",
            &[&actor, &id, &now],
        )
        .await?;

    Ok(match row.try_get::<_, &str>("status")? {
        "missing_session" => Outcome::MissingSession,
        "missing_agent" => Outcome::MissingAgent,
        "forbidden" => Outcome::Forbidden,
        "unchanged" => Outcome::Unchanged,
        "allowed" => match row.try_get("inbox_id")? {
            Some(inbox_id) => Outcome::Inserted {
                agent: row.try_get("agent_id")?,
                inbox_id,
            },
            None => Outcome::Unchanged,
        },
        _ => unreachable!("unknown stop request decision"),
    })
}

#[cfg(test)]
mod tests {
    use super::{Outcome, request};

    #[tokio::test]
    #[ignore = "requires HYPERIDLE_TEST_PG"]
    async fn stop_request_contract() {
        let config = std::env::var("HYPERIDLE_TEST_PG").unwrap();
        let (db, connection) = hyperidle_pg::connect(&config).await.unwrap();
        tokio::spawn(connection);
        db.batch_execute(
            "CREATE TEMP TABLE users (id text PRIMARY KEY, kind text, owner_user_id text);
             CREATE TEMP TABLE user_teams (user_id text, team_id text);
             CREATE TEMP TABLE agent_sessions (id text PRIMARY KEY, agent_id text, state text);
             CREATE TEMP TABLE inbox (
                 id text PRIMARY KEY, user_id text, reason text, key text,
                 object_id text, created_at text, UNIQUE (user_id, key)
             );
             INSERT INTO users VALUES
                 ('owner', 'human', NULL), ('agent', 'ai', 'owner'), ('member', 'human', NULL);
             INSERT INTO user_teams VALUES ('agent', 'team'), ('member', 'team');
             INSERT INTO agent_sessions VALUES
                 ('running', 'agent', 'running'), ('queued', 'agent', 'queued'),
                 ('ended', 'absent', 'ended'), ('wrong-kind', 'owner', 'running'),
                 ('orphan', 'absent', 'running');",
        )
        .await
        .unwrap();
        let now = "2026-12-23T00:00:00.000Z";
        for (actor, session, expected) in [
            ("owner", "missing", Outcome::MissingSession),
            ("outsider", "ended", Outcome::Unchanged),
            ("owner", "wrong-kind", Outcome::MissingAgent),
            ("owner", "orphan", Outcome::MissingAgent),
            ("outsider", "running", Outcome::Forbidden),
        ] {
            assert_eq!(request(&db, actor, session, now).await.unwrap(), expected);
        }
        for (actor, session) in [("owner", "running"), ("member", "queued")] {
            let Outcome::Inserted { agent, inbox_id } =
                request(&db, actor, session, now).await.unwrap()
            else {
                panic!("expected an inbox row for {session}");
            };
            assert_eq!(agent, "agent");
            let row = db
                .query_one(
                    "SELECT user_id, reason, key, object_id, created_at FROM inbox WHERE id = $1",
                    &[&inbox_id],
                )
                .await
                .unwrap();
            let key = format!("stop-session:{session}");
            for (column, expected) in ["agent", "stop", &key, session, now]
                .into_iter()
                .enumerate()
            {
                assert_eq!(row.get::<_, String>(column), expected);
            }
            assert_eq!(
                request(&db, actor, session, now).await.unwrap(),
                Outcome::Unchanged,
            );
        }
        let count = db
            .query_one("SELECT count(*) FROM inbox", &[])
            .await
            .unwrap();
        assert_eq!(count.get::<_, i64>(0), 2);
    }

    #[tokio::test]
    #[ignore = "requires HYPERIDLE_TEST_PG"]
    async fn stop_races_independent_transactions() {
        let cfg = std::env::var("HYPERIDLE_TEST_PG").unwrap();
        let ((a, ca), (b, cb)) =
            tokio::try_join!(hyperidle_pg::connect(&cfg), hyperidle_pg::connect(&cfg),).unwrap();
        tokio::spawn(ca);
        tokio::spawn(cb);
        let q = "SELECT 'stop_' || replace(gen_random_uuid()::text, '-', '')";
        let schema: String = a.query_one(q, &[]).await.unwrap().get(0);
        let path = format!("SET search_path = {schema}");
        a.batch_execute(&format!(
            "CREATE SCHEMA {schema}; {path};
             CREATE TABLE users (id text PRIMARY KEY, kind text NOT NULL, owner_user_id text);
             CREATE TABLE user_teams (user_id text NOT NULL, team_id text NOT NULL);
             CREATE TABLE agent_sessions (id text PRIMARY KEY, agent_id text NOT NULL, state text NOT NULL);
             CREATE TABLE inbox (id text PRIMARY KEY, user_id text NOT NULL, reason text NOT NULL, key text NOT NULL, object_id text, created_at text NOT NULL);
             CREATE UNIQUE INDEX inbox_user_key_uq ON inbox (user_id, key);
             INSERT INTO users VALUES ('owner','human',NULL),('member','human',NULL),('agent','ai','owner'),('unowned','ai',NULL);
             INSERT INTO user_teams VALUES ('agent','t1'),('agent','t2'),('member','t1'),('member','t2'),('unowned','t1');
             INSERT INTO agent_sessions VALUES ('race-end','agent','running'),('race-abort','agent','running'),('race-dup','agent','running'),('race-inbox','agent','running'),('multi-team','agent','running'),('unowned-s','unowned','running');"
        ))
        .await
        .unwrap();
        b.batch_execute(&path).await.unwrap();
        let now = "2026-12-23T00:00:00.000Z";
        let wait = std::time::Duration::from_millis(50);
        let mut results = Vec::new();
        for (sql, id, finish) in [
            (
                "BEGIN; UPDATE agent_sessions SET state = 'ended' WHERE id = 'race-end'",
                "race-end",
                "COMMIT",
            ),
            (
                "BEGIN; UPDATE agent_sessions SET state = 'ended' WHERE id = 'race-abort'",
                "race-abort",
                "ROLLBACK",
            ),
            (
                "BEGIN; INSERT INTO inbox VALUES ('pre','agent','stop','stop-session:race-inbox','race-inbox','2026-12-23T00:00:00.000Z')",
                "race-inbox",
                "COMMIT",
            ),
        ] {
            b.batch_execute(sql).await.unwrap();
            let (mut blocked, fut) = (false, request(&a, "owner", id, now));
            tokio::pin!(fut);
            tokio::select! { _ = &mut fut => {} _ = tokio::time::sleep(wait) => { blocked = true; } }
            b.batch_execute(finish).await.unwrap();
            results.push((blocked, fut.await.unwrap()));
        }
        let (r1, r2) = tokio::join!(
            request(&a, "owner", "race-dup", now),
            request(&b, "member", "race-dup", now)
        );
        let multi = request(&a, "member", "multi-team", now).await.unwrap();
        let unowned = request(&a, "member", "unowned-s", now).await.unwrap();
        let rows = a
            .query("SELECT key FROM inbox ORDER BY key", &[])
            .await
            .unwrap();
        let keys: Vec<String> = rows.iter().map(|r| r.get(0)).collect();
        let drop_sql = format!("DROP SCHEMA IF EXISTS {schema} CASCADE");
        a.batch_execute(&drop_sql).await.unwrap();
        assert!(results.iter().all(|(blocked, _)| *blocked));
        assert_eq!(
            (&results[0].1, &results[2].1),
            (&Outcome::Unchanged, &Outcome::Unchanged)
        );
        let ins = |o: &Outcome| matches!(o, Outcome::Inserted { .. });
        assert!(ins(&results[1].1) && ins(&multi) && ins(&unowned));
        assert_eq!(
            [r1.unwrap(), r2.unwrap()].iter().filter(|o| ins(o)).count(),
            1
        );
        assert_eq!(
            keys.join(","),
            "stop-session:multi-team,stop-session:race-abort,stop-session:race-dup,stop-session:race-inbox,stop-session:unowned-s"
        );
    }
}
