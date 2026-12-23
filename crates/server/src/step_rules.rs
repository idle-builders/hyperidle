use crate::cron::{CronError, parse};
use serde_json::{Value, json};

use tokio_postgres::{Error, Transaction};

/// Validate the rules that apply after the step input shape has been checked.
pub async fn problem(
    tx: &Transaction<'_>,
    step: &Value,
    ids: &[String],
    i: usize,
) -> Result<Option<Value>, Error> {
    let issue = |code: &str, message: &str| {
        Some(json!({"code": code, "message": message, "path": format!("steps.{i}")}))
    };
    let event = step["event"].as_str();
    let schedule = step["schedule"].as_str();
    if event.is_some() && schedule.is_some() {
        return Ok(issue(
            "trigger_exclusive",
            "A step starts on an event or a schedule, not both.",
        ));
    }
    if let Some(schedule) = schedule
        && let Err(CronError::InvalidExpression(message)) = parse(schedule)
    {
        return Ok(issue("invalid_schedule", &message));
    }
    if let Some(filter) = step["filter"].as_object() {
        if event.is_none() {
            return Ok(issue(
                "invalid_filter",
                "Only an event trigger has a filter.",
            ));
        }
        if filter.get("state").and_then(Value::as_str).is_some()
            && !matches!(event, Some("task.created" | "task.changed"))
        {
            return Ok(issue(
                "invalid_filter",
                "A state filter needs a task event.",
            ));
        }
        if let Some(prior_step) = filter.get("step").and_then(Value::as_str) {
            if event != Some("task.changed") {
                return Ok(issue("invalid_filter", "A step filter needs task.changed."));
            }
            if !ids.iter().any(|id| id == prior_step) {
                return Ok(issue(
                    "invalid_filter",
                    "A step filter names a step of this workflow.",
                ));
            }
        }
    }

    let who = &step["who"];
    let agent = match who["type"].as_str() {
        Some("program") => {
            let program = who["program"].as_str().unwrap_or_default();
            return Ok(match program {
                "claude" | "codex" => None,
                _ => issue("unknown_program", &format!("Unknown program '{program}'.")),
            });
        }
        Some("agent") => true,
        Some("person") => false,
        _ => return Ok(None),
    };
    let id = who[if agent { "agentId" } else { "userId" }]
        .as_str()
        .unwrap_or_default();
    let Some(user) = tx
        .query_opt(
            "SELECT name, kind, role, status FROM users WHERE id = $1",
            &[&id],
        )
        .await?
    else {
        return Ok(issue("who_not_found", &format!("No one with id '{id}'.")));
    };
    let name: &str = user.try_get("name")?;
    let kind: &str = user.try_get("kind")?;
    if agent {
        let role: &str = user.try_get("role")?;
        let status: &str = user.try_get("status")?;
        if kind != "ai" || role == "system" || !matches!(status, "active" | "idle") {
            return Ok(issue(
                "agent_not_runnable",
                &format!("Agent '{name}' is not runnable."),
            ));
        }
    } else if kind != "human" {
        return Ok(issue("not_a_person", &format!("'{name}' is not a person.")));
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio_postgres::NoTls;

    async fn connect() -> tokio_postgres::Client {
        let config = std::env::var("HYPERIDLE_TEST_PG").expect("set HYPERIDLE_TEST_PG");
        let (client, connection) = tokio_postgres::connect(&config, NoTls).await.unwrap();
        tokio::spawn(async move { connection.await.unwrap() });
        client
    }

    #[tokio::test]
    #[ignore = "requires HYPERIDLE_TEST_PG"]
    async fn validates_triggers_filters_and_programs() {
        let mut client = connect().await;
        let tx = client.transaction().await.unwrap();
        let ids = ["prior".to_owned()];
        let cases = [
            (
                json!({"event":"task.changed","schedule":"bad"}),
                "trigger_exclusive",
                "A step starts on an event or a schedule, not both.",
            ),
            (
                json!({"schedule":"bad","filter":{}}),
                "invalid_schedule",
                "Invalid cron expression: expected 5 fields, got 1",
            ),
            (
                json!({"schedule":"0 9 * * *","filter":{"objectId":"o1"}}),
                "invalid_filter",
                "Only an event trigger has a filter.",
            ),
            (
                json!({"filter":{}}),
                "invalid_filter",
                "Only an event trigger has a filter.",
            ),
            (
                json!({"event":"thread.created","filter":{"state":"done","step":"missing"}}),
                "invalid_filter",
                "A state filter needs a task event.",
            ),
            (
                json!({"event":"task.created","filter":{"step":"missing"}}),
                "invalid_filter",
                "A step filter needs task.changed.",
            ),
            (
                json!({"event":"task.changed","filter":{"step":"missing"}}),
                "invalid_filter",
                "A step filter names a step of this workflow.",
            ),
            (
                json!({"who":{"type":"program","program":"other"}}),
                "unknown_program",
                "Unknown program 'other'.",
            ),
        ];
        for (mut step, code, message) in cases {
            if step.get("who").is_none() {
                step["who"] = json!({"type":"program","program":"codex"});
            }
            assert_eq!(
                problem(&tx, &step, &ids, 2).await.unwrap(),
                Some(json!({"code":code,"message":message,"path":"steps.2"}))
            );
        }
        for step in [
            json!({"event":"task.changed","filter":{"step":"prior","state":"done"},"who":{"type":"program","program":"codex"}}),
            json!({"event":"task.created","filter":{"state":"done"},"who":{"type":"program","program":"claude"}}),
            json!({"event":"document.changed","filter":{"objectId":"doc-1"},"who":{"type":"program","program":"claude"}}),
            json!({"event":"thread.created","filter":{"state":null},"who":{"type":"program","program":"claude"}}),
            json!({"schedule":"0 0 31 2 *","who":{"type":"program","program":"claude"}}),
            json!({"schedule":"5-1 * * * *","who":{"type":"program","program":"claude"}}),
            json!({"schedule":"* * sun * *","who":{"type":"program","program":"claude"}}),
        ] {
            assert_eq!(problem(&tx, &step, &ids, 2).await.unwrap(), None, "{step}");
        }
    }

    #[tokio::test]
    #[ignore = "requires HYPERIDLE_TEST_PG"]
    async fn checks_current_user_kind_role_and_status() {
        let mut client = connect().await;
        let tx = client.transaction().await.unwrap();
        tx.batch_execute(
            "CREATE TEMP TABLE users (id text PRIMARY KEY, name text NOT NULL,
               kind text NOT NULL, role text NOT NULL, status text NOT NULL);
             INSERT INTO pg_temp.users VALUES
               ('p', 'Pat', 'human', 'member', 'retired'),
               ('a', 'Ari', 'ai', 'member', 'idle'),
               ('b', 'Bea', 'ai', 'member', 'active'),
               ('i', 'Ike', 'ai', 'member', 'inactive'),
               ('s', 'System', 'ai', 'system', 'active');",
        )
        .await
        .unwrap();
        let person = json!({"who":{"type":"person","userId":"p"}});
        let idle_agent = json!({"who":{"type":"agent","agentId":"a"}});
        let active_agent = json!({"who":{"type":"agent","agentId":"b"}});
        assert_eq!(problem(&tx, &person, &[], 0).await.unwrap(), None);
        assert_eq!(problem(&tx, &idle_agent, &[], 0).await.unwrap(), None);
        assert_eq!(problem(&tx, &active_agent, &[], 0).await.unwrap(), None);
        tx.execute(
            "UPDATE pg_temp.users SET status = 'retired' WHERE id = 'a'",
            &[],
        )
        .await
        .unwrap();
        for (who, code, message) in [
            (
                json!({"type":"agent","agentId":"a"}),
                "agent_not_runnable",
                "Agent 'Ari' is not runnable.",
            ),
            (
                json!({"type":"agent","agentId":"i"}),
                "agent_not_runnable",
                "Agent 'Ike' is not runnable.",
            ),
            (
                json!({"type":"agent","agentId":"s"}),
                "agent_not_runnable",
                "Agent 'System' is not runnable.",
            ),
            (
                json!({"type":"agent","agentId":"p"}),
                "agent_not_runnable",
                "Agent 'Pat' is not runnable.",
            ),
            (
                json!({"type":"agent","agentId":"x"}),
                "who_not_found",
                "No one with id 'x'.",
            ),
            (
                json!({"type":"person","userId":"a"}),
                "not_a_person",
                "'Ari' is not a person.",
            ),
            (
                json!({"type":"person","userId":"x"}),
                "who_not_found",
                "No one with id 'x'.",
            ),
        ] {
            assert_eq!(
                problem(&tx, &json!({"who":who}), &[], 0).await.unwrap(),
                Some(json!({"code":code,"message":message,"path":"steps.0"}))
            );
        }
    }
}
