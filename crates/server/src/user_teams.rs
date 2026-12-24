use std::collections::HashSet;

use serde_json::{Value, json};
use tokio_postgres::{Error, Transaction};

const TEAM_BY_NAME: &str = "SELECT id FROM teams WHERE name = $1 ORDER BY created_at, id LIMIT 1";

fn problem(code: &str, message: &str, path: &str) -> Vec<Value> {
    vec![json!({ "code": code, "message": message, "path": path })]
}

fn names(input: &Value) -> Option<Vec<&str>> {
    input["teams"].as_array().map(|values| {
        let mut seen = HashSet::new();
        values
            .iter()
            .filter_map(Value::as_str)
            .filter(|name| seen.insert(*name))
            .collect()
    })
}

async fn global_team(tx: &Transaction<'_>) -> Result<Option<String>, Error> {
    Ok(tx
        .query_opt("SELECT id FROM teams WHERE is_global", &[])
        .await?
        .map(|row| row.get(0)))
}

async fn belongs(tx: &Transaction<'_>, user: &str, team: &str) -> Result<bool, Error> {
    Ok(tx
        .query_opt(
            "SELECT 1 FROM user_teams WHERE user_id = $1 AND team_id = $2",
            &[&user, &team],
        )
        .await?
        .is_some())
}

pub async fn validate(
    tx: &Transaction<'_>,
    actor: &str,
    id: &str,
    input: &Value,
    creating: bool,
) -> Result<Vec<Value>, Error> {
    let (kind, owner): (String, Option<String>) = if creating {
        (
            input["kind"].as_str().unwrap_or_default().to_owned(),
            input["ownerUserId"].as_str().map(str::to_owned),
        )
    } else {
        let Some(row) = tx
            .query_opt(
                "SELECT kind, owner_user_id FROM users WHERE id = $1",
                &[&id],
            )
            .await?
        else {
            return Ok(problem(
                "not_found",
                &format!("No user with id '{id}'."),
                "id",
            ));
        };
        (row.get(0), row.get(1))
    };

    let requested = names(input);
    if creating || requested.is_some() {
        let selected = requested.as_deref().unwrap_or_default();
        if selected.is_empty() {
            return Ok(problem(
                "belonging_required",
                "Every user is in at least one team — name one.",
                "teams",
            ));
        }
        if kind == "ai" && selected.len() > 1 {
            return Ok(problem(
                "agent_one_team",
                "An agent is in exactly one team.",
                "teams",
            ));
        }
        if let Some(owner) = owner {
            let owner_row = tx
                .query_opt("SELECT id FROM users WHERE id = $1", &[&owner])
                .await?;
            if creating && owner_row.is_none() {
                return Ok(problem(
                    "unknown_owner",
                    &format!("No user with id '{owner}'."),
                    "ownerUserId",
                ));
            }
            if owner_row.is_some() {
                let owner_names: HashSet<String> = tx
                    .query(
                        "SELECT t.name FROM teams t JOIN user_teams m ON m.team_id = t.id WHERE m.user_id = $1",
                        &[&owner],
                    )
                    .await?
                    .into_iter()
                    .map(|row| row.get(0))
                    .collect();
                if selected.iter().any(|name| !owner_names.contains(*name)) {
                    return Ok(problem(
                        "agent_team_not_owners",
                        "An owned agent is in one of its owner's teams.",
                        "teams",
                    ));
                }
            }
        }
    }

    if let Some(team) = input["defaultRunnerFor"].as_str().filter(|_| !creating) {
        let path = "defaultRunnerFor";
        if !belongs(tx, actor, team).await? {
            return Ok(problem(
                "not_in_team",
                "Only a member of the team may change its default runner.",
                path,
            ));
        }
        if kind != "human" {
            return Ok(problem(
                "person_only",
                "The default runner must be a person.",
                path,
            ));
        }
        if let Some(selected) = requested {
            let mut remains = global_team(tx).await?.as_deref() == Some(team);
            for name in selected {
                if remains {
                    break;
                }
                remains = tx
                    .query_opt(TEAM_BY_NAME, &[&name])
                    .await?
                    .is_some_and(|row| row.get::<_, String>(0) == team);
            }
            if !remains {
                return Ok(problem(
                    "not_in_team",
                    "The new default runner must be a member of that team after this edit.",
                    path,
                ));
            }
        } else if !belongs(tx, id, team).await? {
            return Ok(problem(
                "not_in_team",
                "The new default runner must be a member of that team.",
                path,
            ));
        }
    }

    Ok(Vec::new())
}

async fn find_or_create(tx: &Transaction<'_>, name: &str, now: &str) -> Result<String, Error> {
    if let Some(row) = tx.query_opt(TEAM_BY_NAME, &[&name]).await? {
        return Ok(row.get(0));
    }
    let row = tx
        .query_opt(
            "INSERT INTO teams (id, name, created_at, is_global)
             VALUES ('team-' || gen_random_uuid()::text, $1, $2, NOT EXISTS (SELECT 1 FROM teams WHERE is_global))
             ON CONFLICT (is_global) WHERE is_global = TRUE DO NOTHING RETURNING id",
            &[&name, &now],
        )
        .await?;
    if let Some(row) = row {
        return Ok(row.get(0));
    }
    // Another transaction created the global team while this insert was waiting.
    if let Some(row) = tx.query_opt(TEAM_BY_NAME, &[&name]).await? {
        return Ok(row.get(0));
    }
    Ok(tx
        .query_one(
            "INSERT INTO teams (id, name, created_at, is_global)
             VALUES ('team-' || gen_random_uuid()::text, $1, $2, false) RETURNING id",
            &[&name, &now],
        )
        .await?
        .get(0))
}

async fn replace_memberships(
    tx: &Transaction<'_>,
    user: &str,
    teams: &[String],
) -> Result<(), Error> {
    tx.execute(
        "DELETE FROM user_teams WHERE user_id = $1 AND NOT (team_id = ANY($2))",
        &[&user, &teams],
    )
    .await?;
    tx.execute(
        "INSERT INTO user_teams (user_id, team_id, is_default_runner)
         SELECT $1, unnest($2::text[]), false ON CONFLICT (user_id, team_id) DO NOTHING",
        &[&user, &teams],
    )
    .await?;
    Ok(())
}

async fn clear_keys(tx: &Transaction<'_>, team: &str) -> Result<Vec<(String, String)>, Error> {
    let rows=tx.query(
        "UPDATE users u SET key_hash = NULL, runner_device_hash = NULL FROM user_teams m
         WHERE m.user_id = u.id AND m.team_id = $1 AND u.kind = 'ai' AND u.owner_user_id IS NULL AND u.key_hash IS NOT NULL RETURNING u.id,old.key_hash",
        &[&team],
    )
    .await?;
    Ok(rows.into_iter().map(|r| (r.get(0), r.get(1))).collect())
}

pub async fn apply(
    tx: &Transaction<'_>,
    id: &str,
    input: &Value,
    now: &str,
    creating: bool,
) -> Result<(Vec<String>, Vec<(String, String)>), Error> {
    let mut released = Vec::new();
    let old = tx
        .query(
            "SELECT team_id FROM user_teams WHERE user_id = $1 ORDER BY team_id",
            &[&id],
        )
        .await?
        .into_iter()
        .map(|row| row.get::<_, String>(0))
        .collect::<Vec<_>>();
    let requested = names(input);
    let runner_team = input["defaultRunnerFor"].as_str().filter(|_| !creating);
    let mut final_teams = old.clone();
    let mut global = None;

    if let Some(selected) = requested.as_ref() {
        let row = tx
            .query_one("SELECT kind FROM users WHERE id = $1", &[&id])
            .await?;
        let human = row.get::<_, String>(0) == "human";
        final_teams.clear();
        for name in selected {
            final_teams.push(find_or_create(tx, name, now).await?);
        }
        if human {
            global = global_team(tx).await?;
            if let Some(team) = &global {
                if !final_teams.contains(team) {
                    final_teams.push(team.clone());
                }
            }
        }

        let mut affected = old.clone();
        affected.extend(final_teams.iter().cloned());
        if let Some(team) = runner_team {
            affected.push(team.to_owned());
        }
        tx.query(
            "SELECT id FROM teams WHERE id = ANY($1) ORDER BY id FOR NO KEY UPDATE",
            &[&affected],
        )
        .await?;
        let leaving: Vec<&String> = old
            .iter()
            .filter(|team| !final_teams.contains(team))
            .collect();
        let runner_leaving: HashSet<String> = tx
            .query(
                "SELECT team_id FROM user_teams WHERE user_id = $1 AND is_default_runner AND NOT (team_id = ANY($2))",
                &[&id, &final_teams],
            )
            .await?
            .into_iter()
            .map(|row| row.get(0))
            .collect();

        replace_memberships(tx, id, &final_teams).await?;
        for team in leaving {
            tx.execute(
                "UPDATE user_teams SET is_default_runner = true
                 WHERE team_id = $1 AND user_id = (
                     SELECT u.id FROM users u JOIN user_teams m ON m.user_id = u.id
                     WHERE m.team_id = $1 AND u.kind = 'human' ORDER BY u.created_at, u.id LIMIT 1
                 ) AND NOT EXISTS (SELECT 1 FROM user_teams WHERE team_id = $1 AND is_default_runner)",
                &[team],
            )
            .await?;
            if runner_leaving.contains(team) {
                released.extend(clear_keys(tx, team).await?);
            }
            if let Some(global_team) = &global {
                let agents = tx
                    .query(
                        "SELECT u.id FROM users u JOIN user_teams m ON m.user_id = u.id
                         WHERE u.owner_user_id = $1 AND u.kind = 'ai' AND m.team_id = $2",
                        &[&id, team],
                    )
                    .await?;
                for agent in agents {
                    replace_memberships(tx, agent.get(0), std::slice::from_ref(global_team))
                        .await?;
                }
            }
        }
        if human {
            tx.execute(
                "UPDATE user_teams m SET is_default_runner = true
                 WHERE m.user_id = $1 AND m.team_id = ANY($2) AND NOT (m.team_id = ANY($3))
                   AND NOT EXISTS (
                       SELECT 1 FROM user_teams WHERE team_id = m.team_id AND is_default_runner
                   )",
                &[&id, &final_teams, &old],
            )
            .await?;
        }
    }

    if let Some(team) = runner_team {
        if requested.is_none() {
            tx.query_opt(
                "SELECT id FROM teams WHERE id = $1 FOR NO KEY UPDATE",
                &[&team],
            )
            .await?;
        }
        let already_runner = tx
            .query_opt(
                "SELECT 1 FROM user_teams WHERE team_id = $1 AND user_id = $2 AND is_default_runner",
                &[&team, &id],
            )
            .await?
            .is_some();
        if !already_runner {
            tx.execute(
                "UPDATE user_teams SET is_default_runner = false WHERE team_id = $1 AND is_default_runner",
                &[&team],
            )
            .await?;
            tx.execute(
                "UPDATE user_teams SET is_default_runner = true WHERE team_id = $1 AND user_id = $2",
                &[&team, &id],
            )
            .await?;
            released.extend(clear_keys(tx, team).await?);
        }
    }
    Ok((final_teams, released))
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
            "CREATE TEMP TABLE teams (
                 id text PRIMARY KEY,
                 name text NOT NULL,
                 created_at text NOT NULL,
                 is_global boolean NOT NULL DEFAULT false
             );
             CREATE UNIQUE INDEX teams_one_global_uq ON teams (is_global) WHERE is_global = TRUE;
             CREATE TEMP TABLE users (
                 id text PRIMARY KEY,
                 kind text NOT NULL,
                 owner_user_id text,
                 created_at text NOT NULL,
                 key_hash text,
                 runner_device_hash text
             );
             CREATE TEMP TABLE user_teams (
                 user_id text NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                 team_id text NOT NULL REFERENCES teams(id) ON DELETE RESTRICT,
                 is_default_runner boolean NOT NULL DEFAULT false,
                 PRIMARY KEY (user_id, team_id)
             );
             CREATE UNIQUE INDEX user_teams_default_runner_uq
                 ON user_teams (team_id) WHERE is_default_runner = TRUE;
             INSERT INTO users VALUES
                 ('finn', 'human', NULL, '2026-01-01T00:00:00Z', NULL, NULL),
                 ('ada', 'human', NULL, '2026-01-02T00:00:00Z', NULL, NULL),
                 ('bo', 'human', NULL, '2026-01-03T00:00:00Z', NULL, NULL),
                 ('owned', 'ai', 'finn', '2026-01-04T00:00:00Z', 'k-owned', NULL),
                 ('unowned', 'ai', NULL, '2026-01-05T00:00:00Z', 'k1','device');",
        )
        .await
        .unwrap();
        db
    }

    fn first_code(problems: Vec<Value>) -> Option<String> {
        problems
            .first()
            .and_then(|v| v["code"].as_str())
            .map(str::to_owned)
    }

    async fn runner_of(db: &impl tokio_postgres::GenericClient, team: &str) -> Option<String> {
        db.query_opt(
            "SELECT user_id FROM user_teams WHERE team_id = $1 AND is_default_runner",
            &[&team],
        )
        .await
        .unwrap()
        .map(|r| r.get(0))
    }

    async fn key_of(db: &impl tokio_postgres::GenericClient, user: &str) -> Option<String> {
        db.query_one("SELECT key_hash FROM users WHERE id = $1", &[&user])
            .await
            .unwrap()
            .get(0)
    }

    #[tokio::test]
    #[ignore = "requires HYPERIDLE_TEST_PG"]
    async fn teams_create_edit_default_runner_permissions_and_rollback() {
        let mut db = setup().await;
        let tx = db.transaction().await.unwrap();

        // Create validation checks.
        assert_eq!(
            first_code(
                validate(&tx, "finn", "finn", &json!({"kind": "human"}), true)
                    .await
                    .unwrap()
            )
            .as_deref(),
            Some("belonging_required")
        );
        assert_eq!(
            first_code(
                validate(
                    &tx,
                    "finn",
                    "unowned",
                    &json!({"kind": "ai", "teams": ["A", "B"]}),
                    true
                )
                .await
                .unwrap()
            )
            .as_deref(),
            Some("agent_one_team")
        );
        assert_eq!(
            first_code(
                validate(
                    &tx,
                    "finn",
                    "owned",
                    &json!({"kind": "ai", "ownerUserId": "ghost", "teams": ["A"]}),
                    true
                )
                .await
                .unwrap()
            )
            .as_deref(),
            Some("unknown_owner")
        );
        // Edit on nonexistent user returns not_found instead of DB RowCount error.
        assert_eq!(
            first_code(
                validate(
                    &tx,
                    "finn",
                    "ghost",
                    &json!({"id": "ghost", "teams": ["A"]}),
                    false
                )
                .await
                .unwrap()
            )
            .as_deref(),
            Some("not_found")
        );

        // First human creates global team ("Company") and non-global team ("Acme").
        let (finn_teams, _) = apply(
            &tx,
            "finn",
            &json!({"kind": "human", "teams": ["Company", "Acme"], "defaultRunnerFor": "ignored"}),
            "t1",
            true,
        )
        .await
        .unwrap();
        assert_eq!(finn_teams.len(), 2);
        let (company, acme) = (finn_teams[0].clone(), finn_teams[1].clone());
        assert!(company.starts_with("team-") && acme.starts_with("team-"));
        let globals: Vec<(String, bool)> = tx
            .query("SELECT name, is_global FROM teams ORDER BY name", &[])
            .await
            .unwrap()
            .into_iter()
            .map(|r| (r.get(0), r.get(1)))
            .collect();
        assert_eq!(
            globals,
            vec![("Acme".into(), false), ("Company".into(), true)]
        );
        assert_eq!(runner_of(&tx, &company).await.as_deref(), Some("finn"));
        assert_eq!(runner_of(&tx, &acme).await.as_deref(), Some("finn"));

        // Duplicate team name resolves to the oldest team by (created_at, id).
        tx.execute(
            "INSERT INTO teams (id, name, created_at, is_global) VALUES ('team-acme-newer', 'Acme', 't9', false)",
            &[],
        )
        .await
        .unwrap();

        // Second human auto-joins global team; Finn remains runner. Bo is in Solo + global only.
        let (ada_teams, _) = apply(
            &tx,
            "ada",
            &json!({"kind": "human", "teams": ["Acme"]}),
            "t2",
            true,
        )
        .await
        .unwrap();
        assert_eq!(ada_teams, vec![acme.clone(), company.clone()]);
        assert_eq!(runner_of(&tx, &acme).await.as_deref(), Some("finn"));
        apply(
            &tx,
            "bo",
            &json!({"kind": "human", "teams": ["Solo"]}),
            "t3",
            true,
        )
        .await
        .unwrap();

        // Owned agent team validation + placement.
        assert_eq!(
            first_code(
                validate(
                    &tx,
                    "finn",
                    "owned",
                    &json!({"kind": "ai", "ownerUserId": "finn", "teams": ["Solo"]}),
                    true
                )
                .await
                .unwrap()
            )
            .as_deref(),
            Some("agent_team_not_owners")
        );
        apply(
            &tx,
            "owned",
            &json!({"kind": "ai", "ownerUserId": "finn", "teams": ["Acme", "Acme"]}),
            "t4",
            true,
        )
        .await
        .unwrap();
        apply(
            &tx,
            "unowned",
            &json!({"kind": "ai", "teams": ["Acme"]}),
            "t4",
            true,
        )
        .await
        .unwrap();

        // defaultRunnerFor permission checks.
        assert_eq!(
            first_code(
                validate(
                    &tx,
                    "bo",
                    "ada",
                    &json!({"id": "ada", "defaultRunnerFor": acme}),
                    false
                )
                .await
                .unwrap()
            )
            .as_deref(),
            Some("not_in_team")
        );
        assert_eq!(
            first_code(
                validate(
                    &tx,
                    "finn",
                    "unowned",
                    &json!({"id": "unowned", "defaultRunnerFor": acme}),
                    false
                )
                .await
                .unwrap()
            )
            .as_deref(),
            Some("person_only")
        );
        assert_eq!(
            first_code(
                validate(
                    &tx,
                    "finn",
                    "bo",
                    &json!({"id": "bo", "defaultRunnerFor": acme}),
                    false
                )
                .await
                .unwrap()
            )
            .as_deref(),
            Some("not_in_team")
        );
        assert_eq!(
            first_code(
                validate(
                    &tx,
                    "ada",
                    "finn",
                    &json!({"id": "finn", "teams": ["Solo"], "defaultRunnerFor": acme}),
                    false
                )
                .await
                .unwrap()
            )
            .as_deref(),
            Some("not_in_team")
        );
        // Global team is silently preserved, so defaultRunnerFor on global team stays valid.
        assert!(
            validate(
                &tx,
                "finn",
                "ada",
                &json!({"id": "ada", "teams": ["Solo"], "defaultRunnerFor": company}),
                false
            )
            .await
            .unwrap()
            .is_empty()
        );

        // Same-runner no-op preserves unowned agent keys.
        apply(
            &tx,
            "finn",
            &json!({"id": "finn", "defaultRunnerFor": acme}),
            "t5",
            false,
        )
        .await
        .unwrap();
        assert_eq!(key_of(&tx, "unowned").await.as_deref(), Some("k1"));

        // Non-runner Ada leaving Acme preserves Finn as runner and preserves keys.
        apply(
            &tx,
            "ada",
            &json!({"id": "ada", "teams": ["Solo"]}),
            "t6",
            false,
        )
        .await
        .unwrap();
        assert_eq!(runner_of(&tx, &acme).await.as_deref(), Some("finn"));
        assert_eq!(key_of(&tx, "unowned").await.as_deref(), Some("k1"));

        // Ada rejoins Acme and takes default runner -> clears unowned key only.
        apply(
            &tx,
            "ada",
            &json!({"id": "ada", "teams": ["Acme"], "defaultRunnerFor": acme}),
            "t7",
            false,
        )
        .await
        .unwrap();
        assert_eq!(runner_of(&tx, &acme).await.as_deref(), Some("ada"));
        assert_eq!(key_of(&tx, "unowned").await, None);
        assert_eq!(key_of(&tx, "owned").await.as_deref(), Some("k-owned"));

        assert!(
            tx.query_one(
                "SELECT runner_device_hash IS NULL FROM users WHERE id='unowned'",
                &[]
            )
            .await
            .unwrap()
            .get::<_, bool>(0)
        );
        // Restore key, return runner to Finn, then Finn leaves Acme:
        // Ada becomes runner, unowned key cleared, Finn's owned agent moves to global, Finn stays in global.
        tx.execute("UPDATE users SET key_hash = 'k2' WHERE id = 'unowned'", &[])
            .await
            .unwrap();
        apply(
            &tx,
            "finn",
            &json!({"id": "finn", "defaultRunnerFor": acme}),
            "t8",
            false,
        )
        .await
        .unwrap();
        tx.execute("UPDATE users SET key_hash = 'k3' WHERE id = 'unowned'", &[])
            .await
            .unwrap();
        let (after_leave, _) = apply(
            &tx,
            "finn",
            &json!({"id": "finn", "teams": ["Other"]}),
            "t9",
            false,
        )
        .await
        .unwrap();
        assert!(after_leave.contains(&company));
        assert_eq!(runner_of(&tx, &acme).await.as_deref(), Some("ada"));
        assert_eq!(key_of(&tx, "unowned").await, None);
        assert_eq!(key_of(&tx, "owned").await.as_deref(), Some("k-owned"));
        let owned_team: String = tx
            .query_one(
                "SELECT team_id FROM user_teams WHERE user_id = 'owned'",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(owned_team, company);
        tx.commit().await.unwrap();

        // Rollback discards team creation, runner handoff, and key clear atomically.
        db.execute(
            "UPDATE users SET key_hash = 'k-keep' WHERE id = 'unowned'",
            &[],
        )
        .await
        .unwrap();
        let tx = db.transaction().await.unwrap();
        apply(
            &tx,
            "ada",
            &json!({"id": "ada", "teams": ["RollbackTeam"]}),
            "t10",
            false,
        )
        .await
        .unwrap();
        tx.rollback().await.unwrap();
        let rb_team: i64 = db
            .query_one(
                "SELECT count(*) FROM teams WHERE name = 'RollbackTeam'",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(rb_team, 0);
        assert_eq!(runner_of(&db, &acme).await.as_deref(), Some("ada"));
        assert_eq!(key_of(&db, "unowned").await.as_deref(), Some("k-keep"));
    }
}
