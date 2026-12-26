mod support;
use serde_json::{Value, json};
use tokio::net::TcpListener;
#[test]
#[ignore = "requires disposable PostgreSQL"]
fn workflow_events() {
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
    let act = async |action: &str, body: Value| {
        let (status, v) = support::action(addr, action, Some("secret"), body).await;
        assert_eq!(status, 200, "{v}");
        v["data"].clone()
    };
    let wf=act("edit_workflow",json!({"add":[{"teamId":"t","name":"On work","steps":[
        {"id":"start","who":{"type":"agent","agentId":"agent"},"event":"task.created"},
        {"id":"finish","who":{"type":"person","userId":"other"},"event":"task.changed","filter":{"state":"done","step":"start"}}
    ]}]})).await;
    let id = &wf[0]["id"];
    db.read()
        .await
        .batch_execute("UPDATE workflow_steps SET created_at='2020'")
        .await
        .unwrap();
    act("edit_task", json!({"teamId":"t","title":"Source"})).await;
    let count = async |sql: &str| {
        db.read()
            .await
            .query_one(sql, &[])
            .await
            .unwrap()
            .get::<_, i64>(0)
    };
    assert_eq!(
        count("SELECT count(*) FROM pending_workflow_events").await,
        1
    );
    let (other, conn) = url
        .parse::<tokio_postgres::Config>()
        .unwrap()
        .dbname(schema)
        .connect(tokio_postgres::NoTls)
        .await
        .unwrap();
    tokio::spawn(conn);
    // Removal takes the workflow lock before cascading into the queue.
    other
        .batch_execute("BEGIN; SELECT id FROM workflows FOR UPDATE")
        .await
        .unwrap();
    let busy =
        tokio::time::timeout(std::time::Duration::from_secs(1), inbox.process_events()).await;
    other.batch_execute("ROLLBACK").await.unwrap();
    assert!(
        busy.expect("delivery must yield to workflow edits")
            .is_err()
    );
    db.read()
        .await
        .batch_execute("UPDATE pending_workflow_events SET retry_at=now()")
        .await
        .unwrap();
    let second = hyperidle_server::Inbox::new(std::sync::Arc::new(tokio::sync::RwLock::new(other)));
    let (a, b) = tokio::join!(inbox.process_events(), second.process_events());
    assert_eq!(a.unwrap() + b.unwrap(), 1);
    assert_eq!(
        count("SELECT count(*) FROM inbox WHERE reason='task_run'").await,
        1
    );
    let task: String = db
        .read()
        .await
        .query_one("SELECT id FROM tasks WHERE workflow_step_id='start'", &[])
        .await
        .unwrap()
        .get(0);
    act("edit_task", json!({"id":task,"state":"in_progress"})).await;
    assert_eq!(second.process_events().await.unwrap(), 0);
    act("edit_task", json!({"id":task,"state":"done"})).await;
    assert_eq!(second.process_events().await.unwrap(), 1);
    assert_eq!(second.process_events().await.unwrap(), 0);
    assert_eq!(
        count("SELECT count(*) FROM tasks WHERE workflow_step_id='finish'").await,
        1
    );
    act("edit_workflow", json!({"change":[{"id":id,"paused":true}]})).await;
    act("edit_task", json!({"teamId":"t","title":"Paused"})).await;
    assert_eq!(inbox.process_events().await.unwrap(), 0);
    act("edit_workflow",json!({"add":[{"teamId":"t","name":"On docs","steps":[{"id":"docs","who":{"type":"agent","agentId":"agent"},"event":"document.created"}]}]})).await;
    db.read()
        .await
        .batch_execute("UPDATE workflow_steps SET created_at='2020'")
        .await
        .unwrap();
    act(
        "edit_document",
        json!({"id":"personal","title":"Private","scopeKind":"user"}),
    )
    .await;
    db.read()
        .await
        .batch_execute(
            "UPDATE documents SET scope_kind='factory',scope_id=NULL WHERE id='personal'",
        )
        .await
        .unwrap();
    assert_eq!(
        inbox.process_events().await.unwrap(),
        0,
        "private at creation"
    );
    act(
        "edit_document",
        json!({"id":"shared","title":"Shared","scopeKind":"factory"}),
    )
    .await;
    act(
        "edit_document",
        json!({"id":"shared","scopeKind":"user","version":1}),
    )
    .await;
    assert_eq!(
        inbox.process_events().await.unwrap(),
        0,
        "private at delivery"
    );
    act(
        "edit_document",
        json!({"id":"visible","title":"Visible","scopeKind":"factory"}),
    )
    .await;
    db.read().await.batch_execute("ALTER TABLE tasks ADD CONSTRAINT refuse_event CHECK(workflow_step_id <> 'docs') NOT VALID").await.unwrap();
    assert!(inbox.process_events().await.is_err());
    assert_eq!(
        count("SELECT count(*) FROM tasks WHERE workflow_step_id='docs'").await,
        0
    );
    assert_eq!(
        count("SELECT count(*) FROM pending_workflow_events WHERE step_id='docs'").await,
        1
    );
    db.read().await.batch_execute("ALTER TABLE tasks DROP CONSTRAINT refuse_event;UPDATE pending_workflow_events SET retry_at=now()").await.unwrap();
    assert_eq!(second.process_events().await.unwrap(), 1);
    assert_eq!(
        count("SELECT count(*) FROM tasks WHERE workflow_step_id='docs'").await,
        1
    );

    // Mid-delivery rollback: person step fails during askPerson message insert after task+thread staged.
    act("edit_workflow",json!({"add":[{"teamId":"t","name":"Ask person","steps":[{"id":"ask","who":{"type":"person","userId":"other"},"event":"document.changed","filter":{"objectId":"visible"}}]}]})).await;
    db.read()
        .await
        .batch_execute("UPDATE workflow_steps SET created_at='2020'")
        .await
        .unwrap();
    act(
        "edit_document",
        json!({"id":"visible","body":"updated","version":1}),
    )
    .await;
    let threads_before = count("SELECT count(*) FROM threads").await;
    db.read()
        .await
        .batch_execute("ALTER TABLE messages ADD CONSTRAINT refuse_msg CHECK(sender_id <> 'system:propagation') NOT VALID")
        .await
        .unwrap();
    assert!(inbox.process_events().await.is_err());
    assert_eq!(
        count("SELECT count(*) FROM tasks WHERE workflow_step_id='ask'").await,
        0,
        "task rolled back when askPerson message failed"
    );
    assert_eq!(
        count("SELECT count(*) FROM threads").await,
        threads_before,
        "thread rolled back when askPerson message failed"
    );
    assert_eq!(
        count("SELECT count(*) FROM pending_workflow_events WHERE step_id='ask'").await,
        1
    );
    db.read()
        .await
        .batch_execute("ALTER TABLE messages DROP CONSTRAINT refuse_msg;UPDATE pending_workflow_events SET retry_at=now()")
        .await
        .unwrap();
    assert_eq!(inbox.process_events().await.unwrap(), 1);
    assert_eq!(
        count("SELECT count(*) FROM tasks WHERE workflow_step_id='ask'").await,
        1
    );

    // Deleted threads have no team reach at creation or delivery (team-hosted and document-hosted).
    act(
        "edit_workflow",
        json!({"add":[{"teamId":"t","name":"On threads","steps":[
            {"id":"th-created","who":{"type":"agent","agentId":"agent"},"event":"thread.created"},
            {"id":"th-msg","who":{"type":"agent","agentId":"agent"},"event":"thread.message"},
            {"id":"th-changed","who":{"type":"agent","agentId":"agent"},"event":"thread.changed"}
        ]}]}),
    )
    .await;
    db.read()
        .await
        .batch_execute("UPDATE workflow_steps SET created_at='2020'")
        .await
        .unwrap();

    // Direct thread and other-team thread never reach team t.
    act(
        "send_message",
        json!({"recipients":["other"],"text":"private dm"}),
    )
    .await;
    let other_thread = act(
        "adjust_thread",
        json!({"host":{"kind":"team","id":"t_out"},"title":"Other team"}),
    )
    .await;
    let other_thread_id = other_thread["thread"]["id"].as_str().unwrap().to_owned();
    act(
        "send_message",
        json!({"threadId":other_thread_id,"text":"other team msg"}),
    )
    .await;
    assert_eq!(
        inbox.process_events().await.unwrap(),
        0,
        "direct and other-team threads do not fire"
    );

    // Team thread created, messaged, then soft-deleted before delivery -> none of the 3 events fire.
    let doomed = act(
        "adjust_thread",
        json!({"host":{"kind":"team","id":"t"},"title":"Doomed"}),
    )
    .await;
    let doomed_id = doomed["thread"]["id"].as_str().unwrap().to_owned();
    act(
        "send_message",
        json!({"threadId":doomed_id,"text":"before delete"}),
    )
    .await;
    act("adjust_thread", json!({"id":doomed_id,"deleted":true})).await;
    assert_eq!(
        inbox.process_events().await.unwrap(),
        0,
        "deleted team thread must not fire at deletion or delivery"
    );

    // Document-hosted thread soft-deleted before delivery -> does not fire.
    let doc_thread = act(
        "adjust_thread",
        json!({"host":{"kind":"document","id":"visible"},"title":"Doc thread"}),
    )
    .await;
    let doc_thread_id = doc_thread["thread"]["id"].as_str().unwrap().to_owned();
    act(
        "send_message",
        json!({"threadId":doc_thread_id,"text":"on doc"}),
    )
    .await;
    act("adjust_thread", json!({"id":doc_thread_id,"deleted":true})).await;
    assert_eq!(
        inbox.process_events().await.unwrap(),
        0,
        "deleted document thread must not fire at deletion or delivery"
    );

    // Live team thread fires thread.created, thread.message, and thread.changed, without looping on its own workflow tasks/threads.
    let live_thread = act(
        "adjust_thread",
        json!({"host":{"kind":"team","id":"t"},"title":"Live"}),
    )
    .await;
    let live_thread_id = live_thread["thread"]["id"].as_str().unwrap().to_owned();
    act(
        "send_message",
        json!({"threadId":live_thread_id,"text":"hello team"}),
    )
    .await;
    act(
        "adjust_thread",
        json!({"id":live_thread_id,"title":"Live renamed"}),
    )
    .await;
    assert_eq!(inbox.process_events().await.unwrap(), 3);
    assert_eq!(inbox.process_events().await.unwrap(), 0, "no loop");
    assert_eq!(
        count("SELECT count(*) FROM tasks WHERE workflow_step_id='th-created'").await,
        1
    );
    assert_eq!(
        count("SELECT count(*) FROM tasks WHERE workflow_step_id='th-msg'").await,
        1
    );
    assert_eq!(
        count("SELECT count(*) FROM tasks WHERE workflow_step_id='th-changed'").await,
        1
    );

    // Pause thread workflow before testing user events, loops, and wake.
    db.read()
        .await
        .batch_execute("UPDATE workflows SET paused=true")
        .await
        .unwrap();

    // User events (user.created, user.changed) + team reach at creation and delivery.
    act(
        "edit_workflow",
        json!({"add":[{"teamId":"t","name":"On users","steps":[
            {"id":"u-created","who":{"type":"agent","agentId":"agent"},"event":"user.created"},
            {"id":"u-changed","who":{"type":"agent","agentId":"agent"},"event":"user.changed"}
        ]}]}),
    )
    .await;
    db.read()
        .await
        .batch_execute("UPDATE workflow_steps SET created_at='2020'")
        .await
        .unwrap();
    // User in OutTeam (t_out) does not reach team t.
    act(
        "edit_user",
        json!({"kind":"ai","name":"OutBot","teams":["OutTeam"]}),
    )
    .await;
    assert_eq!(inbox.process_events().await.unwrap(), 0);
    // User created in Team (t) -> reaches team t and fires user.created.
    let moving_u = act(
        "edit_user",
        json!({"kind":"ai","name":"Mover","teams":["Team"]}),
    )
    .await;
    let moving_uid = moving_u["user"]["id"].as_str().unwrap().to_owned();
    assert_eq!(inbox.process_events().await.unwrap(), 1);
    assert_eq!(
        count("SELECT count(*) FROM tasks WHERE workflow_step_id='u-created'").await,
        1
    );
    // User changed while in team t, then moved to t_out before delivery -> blocked at delivery.
    act("edit_user", json!({"id":moving_uid,"name":"Mover 2"})).await;
    db.read()
        .await
        .batch_execute(&format!(
            "UPDATE user_teams SET team_id='t_out' WHERE user_id='{moving_uid}'"
        ))
        .await
        .unwrap();
    assert_eq!(
        inbox.process_events().await.unwrap(),
        0,
        "user moved out of team before delivery"
    );
    // Teamless user ('agent', no user_teams rows) is company-wide -> fires user.changed for team t.
    act("edit_user", json!({"id":"agent","name":"Writer 2"})).await;
    assert_eq!(inbox.process_events().await.unwrap(), 1);
    assert_eq!(
        count("SELECT count(*) FROM tasks WHERE workflow_step_id='u-changed'").await,
        1
    );

    // Loops: busy worker (including after finishing before delivery) and self-actor agent.
    db.read()
        .await
        .batch_execute("UPDATE workflows SET paused=true")
        .await
        .unwrap();
    let loop_wf = act(
        "edit_workflow",
        json!({"add":[{"teamId":"t","name":"Busy guard","steps":[
            {"id":"work","who":{"type":"program","program":"codex"}},
            {"id":"tidy","who":{"type":"agent","agentId":"agent"},"event":"document.created"}
        ]}]}),
    )
    .await;
    let loop_wf_id = loop_wf[0]["id"].as_str().unwrap().to_owned();
    db.read()
        .await
        .batch_execute("UPDATE workflow_steps SET created_at='2020'")
        .await
        .unwrap();
    act("edit_workflow", json!({"run":["work"]})).await;
    let (work_task_id, worker_id): (String, String) = {
        let row = db
            .read()
            .await
            .query_one(
                "SELECT id,owner_agent_id FROM tasks WHERE workflow_id=$1 AND workflow_step_id='work'",
                &[&loop_wf_id],
            )
            .await
            .unwrap();
        (row.get(0), row.get(1))
    };
    db.read()
        .await
        .execute(
            "UPDATE users SET key_hash=encode(sha256('worker-secret'),'hex') WHERE id=$1",
            &[&worker_id],
        )
        .await
        .unwrap();
    // Worker creates a document, then its task finishes BEFORE delivery -> still busy -> 0 fires.
    let (st, v) = support::action(
        addr,
        "edit_document",
        Some("worker-secret"),
        json!({"title":"Worker note","scopeKind":"team","scopeId":"t"}),
    )
    .await;
    assert_eq!(st, 200, "{v}");
    act("edit_task", json!({"id":work_task_id,"state":"done"})).await;
    assert_eq!(
        inbox.process_events().await.unwrap(),
        0,
        "busy worker does not re-trigger its own workflow even after task ends"
    );
    // Step's own agent creating a document -> self-actor guard blocks it.
    let (st, v) = support::action(
        addr,
        "edit_document",
        Some("runner-secret"),
        json!({"title":"Agent note","scopeKind":"team","scopeId":"t"}),
    )
    .await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(
        inbox.process_events().await.unwrap(),
        0,
        "step's own agent does not trigger itself"
    );

    // Refused delivery (Error::Problems, e.g. bad_step or missing/non-agent owner) is FINAL:
    // deleted from pending_workflow_events and never retried, even if the step is fixed later.
    db.read()
        .await
        .batch_execute(
            "INSERT INTO workflows(id,team_id,name,paused,created_at,updated_at)
               VALUES ('wf-refused','t','Refused flow',false,'2020','2020');
             INSERT INTO workflow_steps(id,workflow_id,position,who,event,created_at,updated_at)
               VALUES ('step-refused','wf-refused',0,'{\"type\":\"agent\"}','document.created','2020','2020');",
        )
        .await
        .unwrap();
    act(
        "edit_document",
        json!({"title":"Refused trigger","scopeKind":"team","scopeId":"t"}),
    )
    .await;
    assert_eq!(
        count("SELECT count(*) FROM pending_workflow_events WHERE step_id='step-refused'").await,
        1
    );
    // Refused step is dropped cleanly (Ok, not DeliveryFailed), leaving 0 pending rows and 0 tasks.
    let _ = inbox.process_events().await.unwrap();
    assert_eq!(
        count("SELECT count(*) FROM pending_workflow_events WHERE step_id='step-refused'").await,
        0,
        "refused event delivery must be final and never retried"
    );
    assert_eq!(
        count("SELECT count(*) FROM tasks WHERE workflow_step_id='step-refused'").await,
        0
    );
    // Fixing the step later must never resurrect the refused delivery.
    db.read()
        .await
        .batch_execute(
            "UPDATE workflow_steps SET who='{\"type\":\"agent\",\"agentId\":\"agent\"}' WHERE id='step-refused'",
        )
        .await
        .unwrap();
    assert_eq!(inbox.process_events().await.unwrap(), 0);
    assert_eq!(
        count("SELECT count(*) FROM tasks WHERE workflow_step_id='step-refused'").await,
        0
    );
    db.read()
        .await
        .batch_execute("UPDATE workflows SET paused=true WHERE id='wf-refused'")
        .await
        .unwrap();

    // Lost database connection mid-delivery leaves the row pending and nothing half-written,
    // so a restarted server delivers it once.
    let before_tidy = count("SELECT count(*) FROM tasks WHERE workflow_step_id='tidy'").await;
    let (drop_db, drop_conn) = url
        .parse::<tokio_postgres::Config>()
        .unwrap()
        .dbname(schema)
        .connect(tokio_postgres::NoTls)
        .await
        .unwrap();
    tokio::spawn(drop_conn);
    drop_db
        .batch_execute("SET search_path=public")
        .await
        .unwrap();
    let drop_pid: i32 = drop_db
        .query_one("SELECT pg_backend_pid()", &[])
        .await
        .unwrap()
        .get(0);
    let drop_inbox =
        hyperidle_server::Inbox::new(std::sync::Arc::new(tokio::sync::RwLock::new(drop_db)));
    let (mut lock_db, lock_conn) = url
        .parse::<tokio_postgres::Config>()
        .unwrap()
        .dbname(schema)
        .connect(tokio_postgres::NoTls)
        .await
        .unwrap();
    tokio::spawn(lock_conn);
    lock_db
        .batch_execute("SET search_path=public")
        .await
        .unwrap();
    act(
        "edit_document",
        json!({"title":"Survives stop","scopeKind":"team","scopeId":"t"}),
    )
    .await;
    assert_eq!(
        count("SELECT count(*) FROM pending_workflow_events WHERE step_id='tidy'").await,
        1
    );
    let threads_before_drop = count("SELECT count(*) FROM threads").await;
    // Hold an exclusive lock on `tasks` so deliver() enters its transaction, acquires the
    // pending row + workflow lock, creates the task's thread, and blocks on INSERT INTO tasks;
    // then terminate drop_db's backend mid-delivery.
    let lock_tx = lock_db.transaction().await.unwrap();
    lock_tx
        .execute("LOCK TABLE tasks IN EXCLUSIVE MODE", &[])
        .await
        .unwrap();
    let drop_run = tokio::spawn(async move { drop_inbox.process_events().await });
    tokio::time::sleep(std::time::Duration::from_millis(80)).await;
    db.read()
        .await
        .execute("SELECT pg_terminate_backend($1)", &[&drop_pid])
        .await
        .unwrap();
    lock_tx.rollback().await.unwrap();
    assert!(
        drop_run.await.unwrap().is_err(),
        "killed backend mid-delivery must return Err"
    );
    assert_eq!(
        count("SELECT count(*) FROM pending_workflow_events WHERE step_id='tidy'").await,
        1,
        "lost DB must keep event pending for restart"
    );
    assert_eq!(
        count("SELECT count(*) FROM tasks WHERE workflow_step_id='tidy'").await,
        before_tidy,
        "lost DB must leave zero half-written tasks"
    );
    assert_eq!(
        count("SELECT count(*) FROM threads").await,
        threads_before_drop,
        "lost DB must leave zero half-written threads"
    );
    assert_eq!(inbox.process_events().await.unwrap(), 1);
    assert_eq!(inbox.process_events().await.unwrap(), 0);
    assert_eq!(
        count("SELECT count(*) FROM tasks WHERE workflow_step_id='tidy'").await,
        before_tidy + 1
    );

    // Wake via run_events_until: HTTP write wakes the background consumer promptly without 30s sleep.
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let runner_inbox = inbox.clone();
    let runner = tokio::spawn(async move { runner_inbox.run_events_until(stop_rx).await });
    act(
        "edit_document",
        json!({"title":"Human note","scopeKind":"team","scopeId":"t"}),
    )
    .await;
    let woke = tokio::time::timeout(std::time::Duration::from_secs(3), async {
        loop {
            if count("SELECT count(*) FROM tasks WHERE workflow_step_id='tidy'").await
                == before_tidy + 2
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await;
    assert!(
        woke.is_ok(),
        "run_events_until should wake promptly on commit"
    );
    let _ = stop_tx.send(());
    tokio::time::timeout(std::time::Duration::from_secs(2), runner)
        .await
        .expect("run_events_until stops cleanly")
        .unwrap();

    server.abort();
}
