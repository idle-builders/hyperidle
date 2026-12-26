use tokio_postgres::{Error, Transaction};

pub struct Effect<'a> {
    pub task: &'a str,
    pub agent: &'a str,
    pub state: &'a str,
    pub current: &'a str,
    pub outcome: Option<&'a str>,
    pub tokens: Option<&'a str>,
    pub now: &'a str,
}

pub async fn apply(tx: &Transaction<'_>, effect: Effect<'_>) -> Result<(), Error> {
    let Effect {
        task,
        agent,
        state,
        current,
        outcome,
        tokens,
        now,
    } = effect;
    if task.is_empty() {
        return Ok(());
    }

    let attempt = match (state, current) {
        ("running", "running") => {
            tx.execute(
                "UPDATE tasks SET state = 'in_progress', updated_at = $2
                 WHERE id = $1 AND state IN ('proposed', 'accepted', 'hold', 'review', 'done')",
                &[&task, &now],
            )
            .await?;
            Some(("requested", "running"))
        }
        ("ended", _) => {
            let status = match outcome.unwrap_or("completed") {
                "completed" => "completed",
                "stopped" => "cancelled",
                _ => "failed",
            };
            Some(("running", status))
        }
        _ => None,
    };

    // Take task row locks before attempt row locks, including on ended reports.
    if let Some(tokens) = tokens.filter(|tokens| !tokens.is_empty() && *tokens != "null") {
        add_tokens(tx, task, tokens, now).await?;
    }

    if let Some((from, to)) = attempt {
        tx.execute(
            "UPDATE task_dispatch_attempts SET status = $4, updated_at = $5
             WHERE task_id = $1 AND agent_id = $2 AND status = $3",
            &[&task, &agent, &from, &to, &now],
        )
        .await?;
    }

    Ok(())
}

/// Adds a report's tokens to the task's total, name by name, in the order the
/// names first came. What is no number is kept as it is; no JSON is an error.
async fn add_tokens(
    tx: &Transaction<'_>,
    task: &str,
    tokens: &str,
    now: &str,
) -> Result<(), Error> {
    tx.execute(
        "UPDATE tasks SET updated_at=$3,tokens_actual_json=(
           SELECT '{'||coalesce(string_agg(to_json(model)||':'||total,',' ORDER BY place),'')||'}' FROM (
             SELECT key model,min(place) place,
               coalesce(trim_scale(sum(CASE json_typeof(value) WHEN 'number' THEN value::text::numeric WHEN 'null' THEN 0 END))::text,min(value::text)) total
             FROM (VALUES (1,coalesce(nullif(tokens_actual_json,''),'{}')::json),(2,$2::text::json)) given(turn,map),
               json_each(CASE json_typeof(map) WHEN 'object' THEN map ELSE '{}' END) WITH ORDINALITY one(key,value,at),
               LATERAL (SELECT array[turn,at] place) p
             GROUP BY key) sums)
         WHERE id=$1",
        &[&task, &tokens, &now],
    )
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{Effect, apply};
    use tokio::sync::Notify;
    use tokio_postgres::{Client, NoTls};

    const DDL: &str = "CREATE TABLE tasks (id text PRIMARY KEY, state text NOT NULL, updated_at text NOT NULL, tokens_actual_json text); CREATE TABLE task_dispatch_attempts (task_id text NOT NULL, agent_id text NOT NULL, status text NOT NULL, updated_at text NOT NULL);";

    fn fx<'a>(t: &'a str, s: &'a str, out: Option<&'a str>, tok: Option<&'a str>) -> Effect<'a> {
        Effect {
            task: t,
            agent: "a1",
            state: s,
            current: s,
            outcome: out,
            tokens: tok,
            now: if s == "ended" { "t2" } else { "t1" },
        }
    }
    async fn pg(schema: &str) -> Client {
        let url = std::env::var("HYPERIDLE_TEST_PG").expect("HYPERIDLE_TEST_PG");
        let (db, conn) = tokio_postgres::connect(&url, NoTls).await.unwrap();
        tokio::spawn(conn);
        if !schema.is_empty() {
            let q = format!("SET search_path TO {schema}, pg_catalog");
            db.batch_execute(&q).await.unwrap();
        }
        db
    }
    async fn run(db: &mut Client, fx: Effect<'_>) -> Result<(), tokio_postgres::Error> {
        let tx = db.transaction().await?;
        apply(&tx, fx).await?;
        tx.commit().await
    }
    async fn one(db: &Client, q: &str) -> String {
        db.query_one(q, &[]).await.unwrap().get(0)
    }
    async fn overlap(s: &str, a: Effect<'_>, b: Effect<'_>) {
        let gate = Notify::new();
        let first = async {
            let mut db = pg(s).await;
            let tx = db.transaction().await.unwrap();
            apply(&tx, a).await.unwrap();
            gate.notify_one();
            tokio::time::sleep(std::time::Duration::from_millis(60)).await;
            tx.commit().await.unwrap();
        };
        tokio::join!(first, async {
            gate.notified().await;
            run(&mut pg(s).await, b).await.unwrap();
        });
    }

    #[tokio::test]
    #[ignore = "requires disposable PostgreSQL"]
    async fn state_attempts_and_tokens() {
        let mut db = pg("").await;
        let tmp = DDL.replace("CREATE TABLE ", "CREATE TEMP TABLE ");
        let seed = "INSERT INTO tasks VALUES ('p','proposed','t0',NULL),('a','accepted','t0',NULL),('h','hold','t0',NULL),('r','review','t0',NULL),('d','done','t0',NULL),('i','in_progress','t0',NULL),('b','blocked','t0',NULL),('k','killed','t0',NULL),('late','accepted','t0',NULL),('e1','in_progress','t0',''),('e2','in_progress','t0','null'),('e3','in_progress','t0','{}'),('e4','in_progress','t0','{\"byTier\":{\"f\":1},\"in\":10}'); INSERT INTO task_dispatch_attempts VALUES ('late','a1','requested','t0'),('o0','a1','requested','t0'),('o0','a2','requested','t0'),('o1','a1','requested','t0'),('o1','a2','requested','t0'),('o2','a1','requested','t0'),('o2','a2','requested','t0'),('o3','a1','requested','t0'),('o3','a2','requested','t0'),('o4','a1','requested','t0'),('o4','a2','requested','t0');";
        db.batch_execute(&format!("{tmp} {seed}")).await.unwrap();
        let noop = fx("", "running", None, Some("bad"));
        run(&mut db, noop).await.unwrap();
        for id in ["p", "a", "h", "r", "d", "i", "b", "k"] {
            run(&mut db, fx(id, "running", None, None)).await.unwrap();
        }
        for skip in [None, Some(""), Some("null")] {
            run(&mut db, fx("b", "queued", None, skip)).await.unwrap();
        }
        let q = "SELECT string_agg(id||':'||state||':'||updated_at||':'||COALESCE(tokens_actual_json,'-'),',' ORDER BY id) FROM tasks WHERE length(id)=1";
        let want = "a:in_progress:t1:-,b:blocked:t0:-,d:in_progress:t1:-,h:in_progress:t1:-,i:in_progress:t0:-,k:killed:t0:-,p:in_progress:t1:-,r:in_progress:t1:-";
        assert_eq!(one(&db, q).await, want);
        let mut late = fx("late", "running", None, Some(r#"{"in":7}"#));
        late.current = "ended";
        run(&mut db, late).await.unwrap();
        for bad in ["bad", "{"] {
            let r = run(&mut db, fx("late", "running", None, Some(bad))).await;
            assert!(r.is_err(), "{bad}");
        }
        let q = "SELECT t.state||':'||a.status||':'||t.tokens_actual_json FROM tasks t, task_dispatch_attempts a WHERE t.id='late' AND a.task_id='late'";
        assert_eq!(one(&db, q).await, r#"accepted:requested:{"in":7}"#);
        // What is no number adds nothing, and names keep their order.
        for odd in ["5", r#"["b"]"#, r#"{"z":2,"in":"1","a":true,"part":1.50}"#] {
            run(&mut db, fx("late", "queued", None, Some(odd)))
                .await
                .unwrap();
        }
        assert_eq!(
            one(&db, q).await,
            r#"accepted:requested:{"in":7,"z":2,"a":true,"part":1.5}"#
        );
        let outs = ["", "completed", "stopped", "failed", "paused"];
        for (i, o) in outs.iter().enumerate() {
            let (id, out) = (format!("o{i}"), (!o.is_empty()).then_some(*o));
            run(&mut db, fx(&id, "ended", out, None)).await.unwrap();
            run(&mut db, fx(&id, "running", None, None)).await.unwrap();
            run(&mut db, fx(&id, "ended", out, None)).await.unwrap();
        }
        let q = "SELECT string_agg(task_id||':'||agent_id||':'||status||':'||updated_at,',' ORDER BY task_id,agent_id) FROM task_dispatch_attempts WHERE task_id LIKE 'o%'";
        let want = "o0:a1:completed:t2,o0:a2:requested:t0,o1:a1:completed:t2,o1:a2:requested:t0,o2:a1:cancelled:t2,o2:a2:requested:t0,o3:a1:failed:t2,o3:a2:requested:t0,o4:a1:failed:t2,o4:a2:requested:t0";
        assert_eq!(one(&db, q).await, want);
        let (a, b) = (r#"{"in":5,"out":null}"#, r#"{"in":null,"out":3.5}"#);
        for id in ["e1", "e2", "e3", "e4"] {
            for (s, t) in [("queued", a), ("queued", "{}"), ("ended", b)] {
                run(&mut db, fx(id, s, None, Some(t))).await.unwrap();
            }
        }
        let q =
            "SELECT string_agg(tokens_actual_json, ' ' ORDER BY id) FROM tasks WHERE id LIKE 'e%'";
        let same = r#"{"in":5,"out":3.5}"#;
        let want = format!(r#"{same} {same} {same} {{"byTier":{{"f":1}},"in":15,"out":3.5}}"#);
        assert_eq!(one(&db, q).await, want);
    }

    #[tokio::test]
    #[ignore = "requires disposable PostgreSQL"]
    async fn concurrent_tokens_and_lock_order() {
        let ns = std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos();
        let schema = format!("effects_test_{}_{ns}", std::process::id());
        let admin = pg("").await;
        let up = format!(
            "CREATE SCHEMA {schema}; SET search_path TO {schema}, pg_catalog; {DDL} INSERT INTO tasks VALUES ('tok','in_progress','t0',NULL),('race','accepted','t0',NULL); INSERT INTO task_dispatch_attempts VALUES ('race','a1','requested','t0');"
        );
        admin.batch_execute(&up).await.unwrap();
        let s = schema.clone();
        let res = tokio::spawn(async move {
            let t1 = fx("tok", "queued", None, Some(r#"{"in":100,"out":25}"#));
            let mut t2 = fx("tok", "queued", None, Some(r#"{"in":200,"c":50}"#));
            (t2.agent, t2.now) = ("a2", "t2");
            overlap(&s, t1, t2).await;
            let r1 = fx("race", "running", None, Some(r#"{"in":40}"#));
            let r2 = fx("race", "ended", Some("completed"), Some(r#"{"in":60}"#));
            overlap(&s, r1, r2).await;
            let q = "SELECT (t1.tokens_actual_json::jsonb = '{\"in\":300,\"out\":25,\"c\":50}'::jsonb)::text||':'||t2.state||':'||a.status||':'||(t2.tokens_actual_json::jsonb->>'in') FROM tasks t1, tasks t2, task_dispatch_attempts a WHERE t1.id='tok' AND t2.id='race' AND a.task_id='race'";
            assert_eq!(one(&pg(&s).await, q).await, "true:in_progress:completed:100");
        })
        .await;
        let down = format!("DROP SCHEMA IF EXISTS {schema} CASCADE");
        admin.batch_execute(&down).await.unwrap();
        res.unwrap();
    }
}
