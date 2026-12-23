mod support;
use serde_json::{Value, json};
use tokio::net::TcpListener;
#[test]
#[ignore = "requires disposable PostgreSQL"]
fn workflow_edit() {
    support::migrated(exercise);
}
async fn exercise(url: &str, schema: &str) {
    let (db, conn) = url
        .parse::<tokio_postgres::Config>()
        .unwrap()
        .dbname(schema)
        .connect(tokio_postgres::NoTls)
        .await
        .unwrap();
    tokio::spawn(conn);
    db.batch_execute(
        "SET search_path=public;
         INSERT INTO users(id,name,kind,role,status,created_at,key_hash) VALUES
           ('me','Me','human','member','active','2025',encode(sha256('secret'),'hex')),
           ('other','Other','human','member','active','2025',encode(sha256('other-secret'),'hex')),
           ('outsider','Outsider','human','member','active','2025',encode(sha256('outsider-secret'),'hex')),
           ('sys','System','ai','system','active','2025',NULL),
           ('system:propagation','HyperIdle','ai','system','active','2025',NULL);
         INSERT INTO teams(id,name,created_at,is_global) VALUES
           ('t','Team','2025',false),
           ('t_out','OutTeam','2025',false);
         INSERT INTO user_teams(user_id,team_id) VALUES
           ('me','t'),
           ('other','t'),
           ('outsider','t_out');
         INSERT INTO users(id,name,kind,role,status,created_at,key_hash) VALUES ('agent','Writer','ai','agent','active','2025',encode(sha256('runner-secret'),'hex'));",
    )
    .await
    .unwrap();
    let db = std::sync::Arc::new(tokio::sync::RwLock::new(db));
    let inbox = hyperidle_server::Inbox::new(db.clone());
    let app = hyperidle_server::router(inbox.clone(), "deployment", "1").unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let edit =
        async |body: Value| support::action(addr, "edit_workflow", Some("secret"), body).await;
    let step = json!({"id":"first","who":{"type":"agent","agentId":"agent"},"schedule":"0 8 * * *","prompt":"Draft notes"});
    let next = json!({"id":"last","who":{"type":"person","userId":"other"},"event":"task.changed","filter":{"state":"done","step":"first"}});
    let add = json!({"add":[{"teamId":"t","name":"Daily","steps":[step,next]}]});
    let forbidden =
        support::action(addr, "edit_workflow", Some("outsider-secret"), add.clone()).await;
    assert_eq!(
        forbidden.1["problems"][0]["code"], "forbidden",
        "{forbidden:?}"
    );
    let saved = edit(add).await;
    assert_eq!(saved.0, 200, "{saved:?}");
    let wf = &saved.1["data"][0];
    let id = &wf["id"];
    assert_eq!(wf["steps"][0]["prompt"], "Draft notes");
    assert!(wf["steps"][0]["nextRunAt"].is_string());
    assert_eq!(wf["steps"][1]["filter"]["step"], "first");
    let bad = edit(json!({"change":[{"id":id,"name":"Lost"}],"run":["absent"]})).await;
    assert_eq!(bad.1["problems"][0]["code"], "not_found");
    let ran = edit(json!({"run":["first","last"]})).await;
    assert_eq!(ran.0, 200, "{ran:?}");
    assert_eq!(ran.1["data"][0]["name"], "Daily");
    let row=db.read().await.query_one("SELECT (SELECT count(*) FROM tasks WHERE workflow_id=$1),(SELECT count(*) FROM inbox WHERE reason='task_run'),(SELECT count(*) FROM messages WHERE payload::jsonb->'refs'->0->>'identityId'='other')",&[&id.as_str()]).await.unwrap();
    for (i, n) in [2, 1, 1].iter().enumerate() {
        assert_eq!(row.get::<_, i64>(i), *n)
    }
    let at = time::OffsetDateTime::now_utc();
    db.read()
        .await
        .batch_execute(
            "UPDATE workflow_steps SET next_run_at='2020' WHERE id='first';
    ALTER TABLE tasks ADD CONSTRAINT fail_fire CHECK(workflow_step_id IS NULL) NOT VALID",
        )
        .await
        .unwrap();
    assert!(inbox.tick_workflows(at).await.is_err());
    let due = async || {
        db.read()
            .await
            .query_one(
                "SELECT next_run_at FROM workflow_steps WHERE id='first'",
                &[],
            )
            .await
            .unwrap()
            .get::<_, String>(0)
    };
    assert_eq!(due().await, "2020");
    db.read()
        .await
        .batch_execute("ALTER TABLE tasks DROP CONSTRAINT fail_fire")
        .await
        .unwrap();
    assert_eq!(inbox.tick_workflows(at).await.unwrap(), 1);
    assert_eq!(inbox.tick_workflows(at).await.unwrap(), 0);
    let fired=db.read().await.query_one("SELECT count(*),count(source_document_id) FROM tasks WHERE workflow_step_id='first' AND description LIKE 'Draft notes%'",&[]).await.unwrap();
    assert_eq!((fired.get::<_, i64>(0), fired.get::<_, i64>(1)), (2, 2));
    let mut kept = step.clone();
    kept.as_object_mut().unwrap().remove("prompt");
    let changed = edit(json!({"change":[{"id":id,"paused":true,"steps":[kept]}]})).await;
    assert_eq!(
        changed.1["data"][0]["steps"][0]["prompt"], wf["steps"][0]["prompt"],
        "{changed:?}"
    );
    assert_eq!(changed.1["data"][0]["steps"][0]["nextRunAt"], due().await);
    db.read()
        .await
        .batch_execute("UPDATE workflow_steps SET next_run_at='2020' WHERE id='first'")
        .await
        .unwrap();
    assert_eq!(inbox.tick_workflows(at).await.unwrap(), 0);
    assert_eq!(edit(json!({"remove":[id]})).await.1["data"], json!([]));
    server.abort();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn workflow_edit_regressions_and_contracts() {
    support::migrated(exercise_regressions);
}

async fn exercise_regressions(url: &str, schema: &str) {
    let connect = async || {
        let (db, conn) = url
            .parse::<tokio_postgres::Config>()
            .unwrap()
            .dbname(schema)
            .connect(tokio_postgres::NoTls)
            .await
            .unwrap();
        tokio::spawn(conn);
        db.batch_execute("SET search_path=public").await.unwrap();
        db
    };
    let db = connect().await;
    db.batch_execute(
        "INSERT INTO users(id,name,kind,role,status,created_at,key_hash) VALUES
           ('me','Me','human','member','active','2025',encode(sha256('secret'),'hex')),
           ('other','Other','human','member','active','2025',encode(sha256('other-secret'),'hex')),
           ('a-twin','Other','human','member','active','2025',encode(sha256('twin-secret'),'hex')),
           ('gone','Gone','human','member','active','2025',encode(sha256('gone-secret'),'hex')),
           ('outsider','Outsider','human','member','active','2025',encode(sha256('outsider-secret'),'hex')),
           ('orgwide','OrgWide','human','member','active','2025',encode(sha256('org-secret'),'hex')),
           ('agent','Writer','ai','agent','active','2025',encode(sha256('runner-secret'),'hex')),
           ('system:propagation','HyperIdle','ai','system','active','2025',NULL);
         INSERT INTO teams(id,name,created_at,is_global) VALUES
           ('t','Team','2025',false),
           ('t_out','OutTeam','2025',false);
         INSERT INTO user_teams(user_id,team_id) VALUES
           ('me','t'),
           ('other','t'),
           ('a-twin','t'),
           ('gone','t'),
           ('outsider','t_out'),
           ('agent','t');
         INSERT INTO plugins(id,name,version,state,scope_kind,scope_team_id,source_kind,source_address,installed_at,updated_at) VALUES
           ('p1','plug','1.0.0','enabled','team','t','bundled','plug','2025','2025');",
    )
    .await
    .unwrap();
    let db = std::sync::Arc::new(tokio::sync::RwLock::new(db));
    let inbox = hyperidle_server::Inbox::new(db.clone());
    let app = hyperidle_server::router(inbox.clone(), "deployment", "1").unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let act = async |key: &str, body: Value| {
        support::action(addr, "edit_workflow", Some(key), body).await
    };

    // 1. Add workflow with program + person (colliding display name) + scheduled steps.
    let saved = act(
        "secret",
        json!({"add":[{
            "teamId":"t",
            "name":"Ship",
            "steps":[
                {"id":"prog","who":{"type":"program","program":"codex"},"schedule":"0 8 * * *","prompt":"Build it"},
                {"id":"human","who":{"type":"person","userId":"other"},"event":"task.changed","filter":{"state":"done","step":"prog"}}
            ]
        }]}),
    )
    .await;
    assert_eq!(saved.0, 200, "{saved:?}");
    let wf = &saved.1["data"][0];
    let wf_id = wf["id"].as_str().unwrap().to_owned();
    let doc_id = wf["steps"][0]["documentId"].as_str().unwrap().to_owned();
    let orig_next = wf["steps"][0]["nextRunAt"].as_str().unwrap().to_owned();

    // 2. Team guard on change, remove, run; org-wide user allowed.
    for (body, path) in [
        (json!({"change":[{"id":wf_id,"name":"Hijack"}]}), "change"),
        (json!({"remove":[wf_id]}), "remove"),
        (json!({"run":["prog"]}), "run"),
    ] {
        let denied = act("outsider-secret", body).await;
        assert_eq!(denied.0, 422, "{denied:?}");
        assert_eq!(denied.1["problems"][0]["code"], "forbidden");
        assert_eq!(denied.1["problems"][0]["path"], path);
    }
    let org_ok = act("org-secret", json!({"change":[{"id":wf_id,"name":"Ship"}]})).await;
    assert_eq!(org_ok.0, 200, "{org_ok:?}");

    // 3. Prompt update preserves documentId and bumps version; same body is a no-op;
    //    step created_at preserved; schedule change updates next_run_at.
    let created_before: String = db
        .read()
        .await
        .query_one("SELECT created_at FROM workflow_steps WHERE id='prog'", &[])
        .await
        .unwrap()
        .get(0);
    let unchanged = act(
        "secret",
        json!({"change":[{"id":wf_id,"steps":[
            {"id":"prog","who":{"type":"program","program":"codex"},"schedule":"0 8 * * *","prompt":"Build it"},
            {"id":"human","who":{"type":"person","userId":"other"},"event":"task.changed","filter":{"state":"done","step":"prog"}}
        ]}]}),
    )
    .await;
    assert_eq!(unchanged.0, 200, "{unchanged:?}");
    let ver1: i32 = db
        .read()
        .await
        .query_one("SELECT version FROM documents WHERE id=$1", &[&doc_id])
        .await
        .unwrap()
        .get(0);
    assert_eq!(ver1, 1);

    let updated = act(
        "secret",
        json!({"change":[{"id":wf_id,"steps":[
            {"id":"prog","who":{"type":"program","program":"codex"},"schedule":"0 9 * * *","prompt":"Build it v2"},
            {"id":"human","who":{"type":"person","userId":"other"},"event":"task.changed","filter":{"state":"done","step":"prog"}}
        ]}]}),
    )
    .await;
    assert_eq!(updated.0, 200, "{updated:?}");
    assert_eq!(updated.1["data"][0]["steps"][0]["documentId"], doc_id);
    assert_eq!(updated.1["data"][0]["steps"][0]["prompt"], "Build it v2");
    assert_ne!(updated.1["data"][0]["steps"][0]["nextRunAt"], orig_next);
    let (ver2, created_after): (i32, String) = {
        let r = db
            .read()
            .await
            .query_one(
                "SELECT (SELECT version FROM documents WHERE id=$1),(SELECT created_at FROM workflow_steps WHERE id='prog')",
                &[&doc_id],
            )
            .await
            .unwrap();
        (r.get(0), r.get(1))
    };
    assert_eq!(ver2, 2);
    assert_eq!(created_after, created_before);

    // 4. Duplicate step ID checks: within same call, across workflows, and after removal with prompt doc.
    let dup_same = act(
        "secret",
        json!({"add":[{"teamId":"t","name":"Dup","steps":[
            {"id":"s1","who":{"type":"program","program":"claude"}},
            {"id":"s1","who":{"type":"program","program":"codex"}}
        ]}]}),
    )
    .await;
    assert_eq!(dup_same.1["problems"][0]["code"], "duplicate_step");
    let dup_other = act(
        "secret",
        json!({"add":[{"teamId":"t","name":"Dup2","steps":[
            {"id":"prog","who":{"type":"program","program":"claude"}}
        ]}]}),
    )
    .await;
    assert_eq!(dup_other.1["problems"][0]["code"], "duplicate_step");
    let ephemeral = act(
        "secret",
        json!({"add":[{"teamId":"t","name":"Temp","steps":[
            {"id":"lingering","who":{"type":"agent","agentId":"agent"},"prompt":"Keep me isolated"}
        ]}]}),
    )
    .await;
    assert_eq!(ephemeral.0, 200, "{ephemeral:?}");
    let temp_id = ephemeral.1["data"][0]["id"].as_str().unwrap().to_owned();
    assert_eq!(act("secret", json!({"remove":[temp_id]})).await.0, 200);
    let reuse_removed = act(
        "secret",
        json!({"add":[{"teamId":"t","name":"Reuse","steps":[
            {"id":"lingering","who":{"type":"agent","agentId":"agent"}}
        ]}]}),
    )
    .await;
    assert_eq!(reuse_removed.1["problems"][0]["code"], "duplicate_step");

    // 5. Manual fire: program step spawns run user + stamps + dispatch; person step mentions exact userId
    //    even with colliding name ('a-twin' vs 'other') and adds them to thread participants.
    let ran = act("secret", json!({"run":["prog","human"]})).await;
    assert_eq!(ran.0, 200, "{ran:?}");
    let prog_row = db
        .read()
        .await
        .query_one(
            "SELECT t.title,t.description,t.state,t.started_by,t.source_document_id,t.owner_agent_id,
                    u.run,u.program,
                    (SELECT count(*) FROM task_dispatch_attempts WHERE task_id=t.id AND agent_id=t.owner_agent_id AND occasion='accepted'),
                    (SELECT count(*) FROM inbox WHERE user_id=t.owner_agent_id AND reason='task_run' AND object_id=t.id)
             FROM tasks t JOIN users u ON u.id=t.owner_agent_id
             WHERE t.workflow_id=$1 AND t.workflow_step_id='prog'",
            &[&wf_id],
        )
        .await
        .unwrap();
    assert_eq!(prog_row.get::<_, &str>(0), "Ship · step 1");
    assert!(
        prog_row.get::<_, &str>(1).starts_with(
            "Build it v2\n\nWorkflow \"Ship\", step 1 of 2. Fired by: run by hand by me"
        )
    );
    assert_eq!(prog_row.get::<_, &str>(2), "accepted");
    assert_eq!(prog_row.get::<_, &str>(3), "system:propagation");
    assert_eq!(prog_row.get::<_, Option<&str>>(4), Some(doc_id.as_str()));
    assert!(prog_row.get::<_, bool>(6));
    assert_eq!(prog_row.get::<_, Option<&str>>(7), Some("codex"));
    assert_eq!(prog_row.get::<_, i64>(8), 1);
    assert_eq!(prog_row.get::<_, i64>(9), 1);

    let human_row = db
        .read()
        .await
        .query_one(
            "SELECT t.title,t.owner_agent_id,th.participants,m.payload
             FROM tasks t JOIN threads th ON th.id=t.thread_id JOIN messages m ON m.thread_id=th.id
             WHERE t.workflow_id=$1 AND t.workflow_step_id='human'",
            &[&wf_id],
        )
        .await
        .unwrap();
    assert_eq!(human_row.get::<_, &str>(0), "Ship · step 2");
    assert_eq!(human_row.get::<_, Option<&str>>(1), None);
    let participants: Vec<String> = serde_json::from_str(human_row.get(2)).unwrap();
    assert!(
        participants.contains(&"other".to_owned()),
        "{participants:?}"
    );
    let payload: Value = serde_json::from_str(human_row.get(3)).unwrap();
    assert_eq!(payload["refs"][0]["identityId"], "other");

    // 6. Regression: plugin contribution detach updates detached_by on subsequent edits (matches TS markDetached).
    db.read()
        .await
        .execute(
            "INSERT INTO plugin_contributions(id,plugin_id,kind,entity_id,created_at) VALUES ('pc1','p1','workflow',$1,'2025')",
            &[&wf_id],
        )
        .await
        .unwrap();
    assert_eq!(
        act("secret", json!({"change":[{"id":wf_id,"name":"Ship A"}]}))
            .await
            .0,
        200
    );
    assert_eq!(
        act(
            "other-secret",
            json!({"change":[{"id":wf_id,"name":"Ship B"}]})
        )
        .await
        .0,
        200
    );
    let detached_by: Option<String> = db
        .read()
        .await
        .query_one(
            "SELECT detached_by FROM plugin_contributions WHERE id='pc1'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(detached_by.as_deref(), Some("other"));

    // 7. Regression: person step with deleted user keeps the created task and succeeds (matches TS askPersonFor).
    let ghost = act(
        "secret",
        json!({"add":[{"teamId":"t","name":"Ghost","steps":[
            {"id":"ghost_step","who":{"type":"person","userId":"gone"},"schedule":"0 8 * * *"}
        ]}]}),
    )
    .await;
    assert_eq!(ghost.0, 200, "{ghost:?}");
    db.read()
        .await
        .execute("DELETE FROM users WHERE id='gone'", &[])
        .await
        .unwrap();
    let ghost_run = act("secret", json!({"run":["ghost_step"]})).await;
    assert_eq!(ghost_run.0, 200, "{ghost_run:?}");
    db.read()
        .await
        .execute(
            "UPDATE workflow_steps SET next_run_at='2020' WHERE id='ghost_step'",
            &[],
        )
        .await
        .unwrap();
    let ghost_at = time::OffsetDateTime::now_utc();
    assert_eq!(inbox.tick_workflows(ghost_at).await.unwrap(), 1);
    let (ghost_tasks, ghost_next): (i64, String) = {
        let r = db
            .read()
            .await
            .query_one(
                "SELECT (SELECT count(*) FROM tasks WHERE workflow_step_id='ghost_step'),(SELECT next_run_at FROM workflow_steps WHERE id='ghost_step')",
                &[],
            )
            .await
            .unwrap();
        (r.get(0), r.get(1))
    };
    assert_eq!(ghost_tasks, 2);
    assert_ne!(ghost_next, "2020");

    // 7b. Clearing a step's schedule clears next_run_at to NULL.
    let cleared = act(
        "secret",
        json!({"change":[{"id":ghost.1["data"][0]["id"],"steps":[
            {"id":"ghost_step","who":{"type":"agent","agentId":"agent"}}
        ]}]}),
    )
    .await;
    assert_eq!(cleared.0, 200, "{cleared:?}");
    assert_eq!(cleared.1["data"][0]["steps"][0]["nextRunAt"], Value::Null);

    // 8. Regression: malformed who JSON returns bad_step instead of creating unowned task / defaulting program.
    db.read()
        .await
        .batch_execute(
            "INSERT INTO workflows(id,team_id,name,paused,created_at,updated_at) VALUES ('badwf','t','Bad',false,'2025','2025');
             INSERT INTO workflow_steps(id,workflow_id,position,who,created_at,updated_at) VALUES
               ('bad_agent','badwf',0,'{\"type\":\"agent\"}','2025','2025'),
               ('bad_prog','badwf',1,'{\"type\":\"program\"}','2025','2025'),
               ('bad_person','badwf',2,'{\"type\":\"person\"}','2025','2025');",
        )
        .await
        .unwrap();
    for step_id in ["bad_agent", "bad_prog", "bad_person"] {
        let res = act("secret", json!({"run":[step_id]})).await;
        assert_eq!(res.0, 422, "{step_id}: {res:?}");
        assert_eq!(
            res.1["problems"][0]["code"], "bad_step",
            "{step_id}: {res:?}"
        );
    }

    // 9. Regression: tied step positions produce deterministic distinct ordinals (step 1 vs step 2).
    db.read()
        .await
        .batch_execute(
            "INSERT INTO workflows(id,team_id,name,paused,created_at,updated_at) VALUES ('tiewf','t','Tie',false,'2025','2025');
             INSERT INTO workflow_steps(id,workflow_id,position,who,created_at,updated_at) VALUES
               ('tie_a','tiewf',0,'{\"type\":\"agent\",\"agentId\":\"agent\"}','2025','2025'),
               ('tie_b','tiewf',0,'{\"type\":\"agent\",\"agentId\":\"agent\"}','2025','2025');",
        )
        .await
        .unwrap();
    let tie_run = act("secret", json!({"run":["tie_a","tie_b"]})).await;
    assert_eq!(tie_run.0, 200, "{tie_run:?}");
    let titles: Vec<String> = db
        .read()
        .await
        .query(
            "SELECT title FROM tasks WHERE workflow_id='tiewf' ORDER BY workflow_step_id",
            &[],
        )
        .await
        .unwrap()
        .iter()
        .map(|r| r.get(0))
        .collect();
    assert_eq!(titles, ["Tie · step 1", "Tie · step 2"]);

    // 10. Two concurrent Inbox clocks racing on the same due step claim and fire exactly once,
    //     and a failing due step does not starve a healthy due step.
    db.read()
        .await
        .batch_execute(
            "UPDATE workflow_steps SET next_run_at='2020' WHERE id='prog';
             INSERT INTO workflows(id,team_id,name,paused,created_at,updated_at) VALUES ('racewf','t','Race',false,'2025','2025');
             INSERT INTO workflow_steps(id,workflow_id,position,who,schedule,next_run_at,created_at,updated_at) VALUES
               ('race_bad','racewf',0,'{\"type\":\"agent\"}','0 8 * * *','2020','2025','2025');",
        )
        .await
        .unwrap();
    let inbox2 = hyperidle_server::Inbox::new(std::sync::Arc::new(tokio::sync::RwLock::new(
        connect().await,
    )));
    let at = time::OffsetDateTime::now_utc();
    let (r1, r2) = tokio::join!(inbox.tick_workflows(at), inbox2.tick_workflows(at));
    assert!(r1.is_err() || r2.is_err());
    let prog_tasks: i64 = db
        .read()
        .await
        .query_one(
            "SELECT count(*) FROM tasks WHERE workflow_step_id='prog'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    // 1 from manual fire + 1 from exactly one clock winner = 2
    assert_eq!(prog_tasks, 2);
    let bad_next: String = db
        .read()
        .await
        .query_one(
            "SELECT next_run_at FROM workflow_steps WHERE id='race_bad'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(bad_next, "2020");

    server.abort();
}
