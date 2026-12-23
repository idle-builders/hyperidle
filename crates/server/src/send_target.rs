use serde_json::{Value, json};
use tokio_postgres::{Error, GenericClient};

#[derive(Debug, PartialEq, Eq)]
pub enum Target {
    Existing(String),
    Create {
        host_kind: String,
        host_id: String,
        members: Vec<String>,
        direct_key: Option<String>,
    },
    Refused(Value),
}

/// Resolve the destination after send input validation.
pub async fn resolve(
    db: &impl GenericClient,
    actor: &str,
    input: &Value,
    caller: Option<&Value>,
) -> Result<Target, Error> {
    if let Some(thread_id) = input["threadId"].as_str() {
        return Ok(Target::Existing(thread_id.into()));
    }

    if let Some(recipients) = input["recipients"].as_array() {
        let mut members = vec![actor.to_owned()];
        for recipient in recipients {
            let recipient = recipient.as_str().expect("validated recipient ID");
            let Some(kind) = user_kind(db, recipient).await? else {
                return Ok(Target::Refused(json!({
                    "code": "recipient_not_found",
                    "message": format!("User {recipient} not found"),
                    "path": "recipients",
                })));
            };
            if recipients.len() == 1 {
                let actor_kind = user_kind(db, actor).await?;
                let (host_kind, host_id) = match (actor_kind.as_deref(), kind.as_str()) {
                    (_, "ai") => ("agent", recipient),
                    (Some("ai"), _) => ("agent", actor),
                    _ => ("user", recipient),
                };
                return direct_target(db, actor, recipient, host_kind, host_id).await;
            }
            if !members.iter().any(|member| member == recipient) {
                members.push(recipient.into());
            }
        }
        return Ok(Target::Create {
            host_kind: "user".into(),
            host_id: actor.into(),
            members,
            direct_key: None,
        });
    }

    let message = if let Some(caller) = caller {
        if let Some(thread_id) = caller["threadId"].as_str() {
            return Ok(Target::Existing(thread_id.into()));
        }
        if let Some(human) = sole_human_for_agent(db, actor).await? {
            return direct_target(db, actor, &human, "agent", actor).await;
        }
        "No thread, no recipients, and no human to reply to."
    } else {
        "No thread, no recipients."
    };
    Ok(Target::Refused(json!({
        "code": "no_reply_recipient",
        "message": message,
    })))
}

async fn user_kind(db: &impl GenericClient, id: &str) -> Result<Option<String>, Error> {
    Ok(db
        .query_opt("SELECT kind FROM users WHERE id = $1", &[&id])
        .await?
        .map(|row| row.get(0)))
}

async fn sole_human_for_agent(
    db: &impl GenericClient,
    agent: &str,
) -> Result<Option<String>, Error> {
    let rows = db
        .query(
            "SELECT human.id,
                    human.created_at,
                    EXISTS (
                        SELECT 1
                        FROM users agent
                        JOIN user_teams agent_team ON agent_team.user_id = agent.id
                        JOIN user_teams human_team ON human_team.team_id = agent_team.team_id
                        WHERE agent.id = $1 AND human_team.user_id = human.id
                    )
             FROM users human
             WHERE human.kind = 'human'",
            &[&agent],
        )
        .await?;
    let mut candidates: Vec<(String, String)> = rows
        .iter()
        .filter(|row| row.get::<_, bool>(2))
        .map(|row| (row.get(0), row.get(1)))
        .collect();
    if candidates.is_empty() {
        candidates = rows.iter().map(|row| (row.get(0), row.get(1))).collect();
    }
    let collator = icu_collator::Collator::try_new(Default::default(), Default::default())
        .expect("default collator");
    // Match JS `a.createdAt === b.createdAt ? a.id.localeCompare(b.id) : a.createdAt.localeCompare(b.createdAt)`.
    candidates.sort_by(|(a_id, a_at), (b_id, b_at)| {
        if a_at == b_at {
            collator.compare(a_id, b_id)
        } else {
            collator.compare(a_at, b_at)
        }
    });
    Ok(candidates.into_iter().next().map(|(id, _)| id))
}

async fn direct_target(
    db: &impl GenericClient,
    actor: &str,
    recipient: &str,
    host_kind: &str,
    host_id: &str,
) -> Result<Target, Error> {
    // JavaScript sorts IDs by UTF-16 code units.
    let mut ids = [actor, recipient];
    ids.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    let direct_key = format!("{}:{}:{host_kind}", ids[0], ids[1]);
    if let Some(row) = db
        .query_opt(
            "SELECT id FROM threads WHERE direct_key = $1 LIMIT 1",
            &[&direct_key],
        )
        .await?
    {
        return Ok(Target::Existing(row.get(0)));
    }
    Ok(Target::Create {
        host_kind: host_kind.into(),
        host_id: host_id.into(),
        members: vec![actor.into(), recipient.into()],
        direct_key: Some(direct_key),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tokio_postgres::NoTls;

    #[tokio::test]
    #[ignore]
    async fn resolves_send_targets() {
        let (db, connection) =
            tokio_postgres::connect(&std::env::var("HYPERIDLE_TEST_PG").unwrap(), NoTls)
                .await
                .unwrap();
        tokio::spawn(async move { connection.await.unwrap() });
        db.batch_execute(
            "SET search_path=pg_temp;
             CREATE TEMP TABLE users (id text PRIMARY KEY, kind text, created_at text);
             CREATE TEMP TABLE user_teams (user_id text, team_id text);
             CREATE TEMP TABLE threads (id text PRIMARY KEY, direct_key text UNIQUE, deleted_at text);
             INSERT INTO users VALUES
                ('😀', 'ai', '2024'), ('\u{e000}', 'human', '2021'),
                ('outside', 'human', '2020'), ('later', 'human', '2022'),
                ('z', 'human', '2021'), ('a', 'human', '2021');
             INSERT INTO user_teams VALUES
                ('😀', 'team'), ('later', 'team'), ('z', 'team'), ('a', 'team');",
        )
        .await
        .unwrap();

        assert_eq!(
            resolve(
                &db,
                "😀",
                &json!({"threadId":"explicit","recipients":["missing"]}),
                None
            )
            .await
            .unwrap(),
            Target::Existing("explicit".into())
        );
        let caller = json!({"threadId":"session"});
        assert_eq!(
            resolve(&db, "😀", &json!({}), Some(&caller)).await.unwrap(),
            Target::Existing("session".into())
        );
        assert_eq!(
            resolve(
                &db,
                "😀",
                &json!({"recipients":["\u{e000}"]}),
                Some(&caller)
            )
            .await
            .unwrap(),
            Target::Create {
                host_kind: "agent".into(),
                host_id: "😀".into(),
                members: vec!["😀".into(), "\u{e000}".into()],
                direct_key: Some("😀:\u{e000}:agent".into())
            }
        );
        db.execute(
            "INSERT INTO threads VALUES ('existing', $1, 'deleted')",
            &[&"😀:\u{e000}:agent"],
        )
        .await
        .unwrap();
        assert_eq!(
            resolve(&db, "\u{e000}", &json!({"recipients":["😀"]}), None)
                .await
                .unwrap(),
            Target::Existing("existing".into())
        );
        assert_eq!(
            resolve(
                &db,
                "😀",
                &json!({"recipients":["later","😀","later","outside"]}),
                None
            )
            .await
            .unwrap(),
            Target::Create {
                host_kind: "user".into(),
                host_id: "😀".into(),
                members: vec!["😀".into(), "later".into(), "outside".into()],
                direct_key: None
            }
        );
        for recipients in [json!(["first"]), json!(["later", "first", "second"])] {
            assert_eq!(
                resolve(&db, "😀", &json!({"recipients":recipients}), Some(&caller))
                    .await
                    .unwrap(),
                Target::Refused(
                    json!({"code":"recipient_not_found","message":"User first not found","path":"recipients"})
                )
            );
        }
        assert_eq!(
            resolve(&db, "😀", &json!({}), None).await.unwrap(),
            Target::Refused(
                json!({"code":"no_reply_recipient","message":"No thread, no recipients."})
            )
        );
        for (setup, human) in [
            ("SELECT 1", "a"),
            ("DELETE FROM user_teams WHERE user_id <> '😀'", "outside"),
        ] {
            db.batch_execute(setup).await.unwrap();
            assert_eq!(
                resolve(&db, "😀", &json!({}), Some(&json!({"threadId":null})))
                    .await
                    .unwrap(),
                Target::Create {
                    host_kind: "agent".into(),
                    host_id: "😀".into(),
                    members: vec!["😀".into(), human.into()],
                    direct_key: Some(format!("{human}:😀:agent"))
                }
            );
        }
        db.batch_execute("DELETE FROM users WHERE kind='human'")
            .await
            .unwrap();
        assert_eq!(
            resolve(&db, "😀", &json!({}), Some(&json!({})))
                .await
                .unwrap(),
            Target::Refused(
                json!({"code":"no_reply_recipient","message":"No thread, no recipients, and no human to reply to."})
            )
        );
    }

    #[tokio::test]
    #[ignore]
    async fn sole_human_matches_locale_compare_and_direct_hosts() {
        let (db, connection) =
            tokio_postgres::connect(&std::env::var("HYPERIDLE_TEST_PG").unwrap(), NoTls)
                .await
                .unwrap();
        tokio::spawn(async move { connection.await.unwrap() });
        db.batch_execute(
            "SET search_path=pg_temp;
             CREATE TEMP TABLE users (id text PRIMARY KEY, kind text, created_at text);
             CREATE TEMP TABLE user_teams (user_id text, team_id text);
             CREATE TEMP TABLE threads (id text PRIMARY KEY, direct_key text UNIQUE, deleted_at text);
             INSERT INTO users VALUES
                ('agent1', 'ai', '2024'),
                ('agent2', 'ai', '2024'),
                ('B', 'human', '2021'),
                ('a', 'human', '2021'),
                ('A', 'human', '2021');
             INSERT INTO user_teams VALUES
                ('agent1', 't1'), ('B', 't1'), ('a', 't1'), ('A', 't1');",
        )
        .await
        .unwrap();

        // Human-to-human direct thread: host_kind = user, host_id = recipient.
        assert_eq!(
            resolve(&db, "a", &json!({"recipients": ["B"]}), None)
                .await
                .unwrap(),
            Target::Create {
                host_kind: "user".into(),
                host_id: "B".into(),
                members: vec!["a".into(), "B".into()],
                direct_key: Some("B:a:user".into()),
            }
        );
        // Agent-to-agent direct thread: host_kind = agent, host_id = recipient.
        assert_eq!(
            resolve(&db, "agent1", &json!({"recipients": ["agent2"]}), None)
                .await
                .unwrap(),
            Target::Create {
                host_kind: "agent".into(),
                host_id: "agent2".into(),
                members: vec!["agent1".into(), "agent2".into()],
                direct_key: Some("agent1:agent2:agent".into()),
            }
        );
        // Duplicate single recipient in a 2-element list takes the multi-recipient branch (no directKey).
        assert_eq!(
            resolve(&db, "a", &json!({"recipients": ["B", "B"]}), None)
                .await
                .unwrap(),
            Target::Create {
                host_kind: "user".into(),
                host_id: "a".into(),
                members: vec!["a".into(), "B".into()],
                direct_key: None,
            }
        );

        // Same created_at: JS localeCompare orders "a" < "A" < "B" (PG C collation orders "A" < "B" < "a").
        assert_eq!(
            resolve(&db, "agent1", &json!({}), Some(&json!({})))
                .await
                .unwrap(),
            Target::Create {
                host_kind: "agent".into(),
                host_id: "agent1".into(),
                members: vec!["agent1".into(), "a".into()],
                direct_key: Some("a:agent1:agent".into()),
            }
        );

        // Fallback reuses an existing direct thread for (agent, human, agent).
        db.execute(
            "INSERT INTO threads VALUES ('agent-dm', 'a:agent1:agent', NULL)",
            &[],
        )
        .await
        .unwrap();
        assert_eq!(
            resolve(&db, "agent1", &json!({}), Some(&json!({})))
                .await
                .unwrap(),
            Target::Existing("agent-dm".into())
        );

        // Different created_at where localeCompare differs from C byte order ("2021-a" < "2021-B").
        db.batch_execute(
            "DELETE FROM threads;
             DELETE FROM user_teams;
             DELETE FROM users WHERE kind = 'human';
             INSERT INTO users VALUES
                ('first_by_byte', 'human', '2021-B'),
                ('first_by_locale', 'human', '2021-a');",
        )
        .await
        .unwrap();
        assert_eq!(
            resolve(&db, "agent1", &json!({}), Some(&json!({})))
                .await
                .unwrap(),
            Target::Create {
                host_kind: "agent".into(),
                host_id: "agent1".into(),
                members: vec!["agent1".into(), "first_by_locale".into()],
                direct_key: Some("agent1:first_by_locale:agent".into()),
            }
        );

        // Punctuation & diacritic localeCompare ties on equal created_at ("u_1" < "u-1", "é" < "f").
        db.batch_execute(
            "DELETE FROM users WHERE kind = 'human';
             INSERT INTO users VALUES
                ('u-1', 'human', '2021'),
                ('u_1', 'human', '2021');",
        )
        .await
        .unwrap();
        assert_eq!(
            resolve(&db, "agent1", &json!({}), Some(&json!({})))
                .await
                .unwrap(),
            Target::Create {
                host_kind: "agent".into(),
                host_id: "agent1".into(),
                members: vec!["agent1".into(), "u_1".into()],
                direct_key: Some("agent1:u_1:agent".into()),
            }
        );

        // Locale-tied distinct created_at (NFC vs NFD): a.createdAt === b.createdAt is false,
        // so localeCompare returns 0 without falling through to id comparison; first DB row wins.
        db.batch_execute(
            "DELETE FROM users WHERE kind = 'human';
             INSERT INTO users VALUES
                ('z', 'human', '2021-\u{00e9}'),
                ('a', 'human', '2021-e\u{0301}');",
        )
        .await
        .unwrap();
        assert_eq!(
            resolve(&db, "agent1", &json!({}), Some(&json!({})))
                .await
                .unwrap(),
            Target::Create {
                host_kind: "agent".into(),
                host_id: "agent1".into(),
                members: vec!["agent1".into(), "z".into()],
                direct_key: Some("agent1:z:agent".into()),
            }
        );
    }
}
