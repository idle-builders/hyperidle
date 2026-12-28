#[path = "support/sockets.rs"]
mod sockets;
mod support;
use serde_json::{Value, json};
use sockets::*;
use tokio::net::TcpListener;
#[test]
#[ignore = "requires disposable PostgreSQL"]
fn send_message() {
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
         ALTER TABLE documents ADD CONSTRAINT inject_failure CHECK(body<>'FAIL');",
    )
    .await
    .unwrap();
    let db = std::sync::Arc::new(tokio::sync::RwLock::new(db));
    let app = hyperidle_server::router(hyperidle_server::Inbox::new(db.clone()), "deployment", "1")
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    db.read().await.batch_execute(r#"INSERT INTO threads(id,participants,created_at,host_kind,host_id,initiator_id,last_active_at,title) VALUES('t','["me","other"]','2025','user','me','me','2025','Notes'),('hidden','["other"]','2025','user','other','other','2025',NULL);
 INSERT INTO messages(id,sender_id,thread_id,created_at,type,payload,client_key)
 SELECT id,CASE WHEN id='b' THEN 'other' ELSE 'me' END,'t','2025-01-01T00:00:00.000Z','plain','{"text":"Hi"}','client-'||id FROM unnest(array['a','b','c','d','e','f']) id;
 UPDATE messages SET payload=json_build_object('text',repeat('x',2047)||'😀','huddle','h')::text WHERE id='a';
 UPDATE messages SET payload='{"text":"hidden","redacted":true}' WHERE id='b';
 UPDATE messages SET type='questionnaire',payload='{"question":"Which?"}',resolved_at='2025' WHERE id='c';
 UPDATE messages SET type='answer',payload='{"resolvesMessageId":"c","option":"A"}' WHERE id='d';
 UPDATE messages SET payload='{"format":"html","text":"private body"}' WHERE id='e';
 UPDATE messages SET deleted_at='2025' WHERE id='f';"#).await.unwrap();
    let send =
        async |input: Value| support::action(addr, "send_message", Some("secret"), input).await;
    let payload = json!({"threadId":"t","text":"Draft","clientKey":"create-001"});
    let (a, b) = tokio::join!(send(payload.clone()), send(payload.clone()));
    assert_eq!(a.0, 200, "{}", a.1);
    assert_eq!(a, b);
    let original = &a.1["data"]["message"];
    assert_eq!(original["payload"], json!({"text":"Draft"}));
    assert_eq!(original["clientKey"], "create-001");
    assert_eq!(
        send(json!({"threadId":"t","text":"Other","clientKey":"create-001"}))
            .await
            .1["problems"][0]["code"],
        "idempotency_conflict"
    );
    assert_eq!(
        send(json!({"threadId":"hidden","text":"Leak"})).await.0,
        422
    );
    let edit = send(json!({"threadId":"t","messageId":original["id"],"text":"Edited"})).await;
    assert_eq!(
        edit.1["data"]["message"]["payload"]["text"], "Edited",
        "{edit:?}"
    );
    assert_eq!(edit.1["data"]["message"]["clientKey"], "create-001");
    let question=send(json!({"threadId":"t","questionnaire":{"title":"Choice","question":"Which?","options":["A","B"]}})).await;
    let q = &question.1["data"]["message"]["id"];
    let answer = json!({"threadId":"t","answer":{"resolvesMessageId":q,"option":"B"},"clientKey":"answer-001"});
    let other = async |input: Value| {
        support::action(addr, "send_message", Some("other-secret"), input).await
    };
    let result = other(answer.clone()).await;
    assert_eq!(result.0, 200, "{result:?}");
    assert_eq!(other(answer).await, result);
    let count: i64 = db
        .read()
        .await
        .query_one(
            "SELECT count(*) FROM messages WHERE client_key IN ('answer-001','create-001')",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(count, 2);
    let (second, driver) = url
        .parse::<tokio_postgres::Config>()
        .unwrap()
        .dbname(schema)
        .connect(tokio_postgres::NoTls)
        .await
        .unwrap();
    tokio::spawn(driver);
    let app = hyperidle_server::router(
        hyperidle_server::Inbox::new(std::sync::Arc::new(tokio::sync::RwLock::new(second))),
        "deployment",
        "1",
    )
    .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr2 = listener.local_addr().unwrap();
    let server2 = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    // There is no version to pass: editing again replaces the text, and `version` is not an input.
    let id = &edit.1["data"]["message"]["id"];
    assert!(edit.1["data"]["message"].get("version").is_none());
    let again = send(json!({"threadId":"t","messageId":id,"text":"Three"})).await;
    assert_eq!(
        again.1["data"]["message"]["payload"]["text"], "Three",
        "{again:?}"
    );
    let bad_version =
        send(json!({"threadId":"t","messageId":id,"version":"v","text":"Four"})).await;
    assert_eq!(bad_version.0, 400, "{bad_version:?}");
    assert_eq!(bad_version.1["code"], "VALIDATION_ERROR", "{bad_version:?}");
    assert_eq!(
        bad_version.1["details"]["issues"][0]["code"], "unrecognized_keys",
        "{bad_version:?}"
    );
    // Authenticated send_message accepts payloads larger than 2 MiB (e.g., large review images).
    let large_parts: Vec<Value> = (0..3)
        .map(|i| {
            json!({
                "kind": "image",
                "id": format!("img-{i}"),
                "label": "L",
                "title": "T",
                "url": format!("data:image/png,{}", "a".repeat(900_000)),
            })
        })
        .collect();
    let large = send(json!({
        "threadId": "missing-thread",
        "review": {"title": "Big", "reasoning": ["One"], "parts": large_parts}
    }))
    .await;
    assert_eq!(large.0, 422, "{large:?}");
    assert_eq!(large.1["problems"][0]["code"], "not_found");
    assert_eq!(
        other(json!({"threadId":"t","messageId":id,"text":"Theirs"}))
            .await
            .1["problems"][0],
        json!({"code":"not_your_message","message":"Only the author can edit a message."})
    );
    // The author may still edit a deleted or redacted message.
    for column in ["deleted_at", "redacted_at"] {
        db.read()
            .await
            .execute(
                &format!("UPDATE messages SET {column}='2026' WHERE id=$1"),
                &[&id.as_str().unwrap()],
            )
            .await
            .unwrap();
        let gone = send(json!({"threadId":"t","messageId":id,"text":column})).await;
        assert_eq!(gone.0, 200, "{gone:?}");
    }
    let race = json!({"recipients":["other"],"text":"@codex draft","clientKey":"ask-0001"});
    let (a, b) = tokio::join!(
        send(race.clone()),
        support::action(addr2, "send_message", Some("secret"), race)
    );
    assert_eq!(a.0, 200, "{a:?}");
    assert_eq!(a, b);
    let counts = async || {
        db.read().await.query_one("SELECT (SELECT count(*) FROM users WHERE run),(SELECT count(*) FROM inbox),(SELECT count(*) FROM messages WHERE client_key='ask-0001'),(SELECT count(*) FROM threads WHERE direct_key IS NOT NULL)",&[]).await.unwrap()
    };
    let row = counts().await;
    for i in 0..4 {
        assert_eq!(row.get::<_, i64>(i), 1, "counter {i}")
    }
    db.read()
        .await
        .batch_execute("ALTER TABLE inbox ADD CONSTRAINT inject_failure CHECK(false) NOT VALID")
        .await
        .unwrap();
    assert_eq!(
        send(json!({"recipients":["outsider"],"text":"@codex rollback"}))
            .await
            .0,
        500
    );
    let row = counts().await;
    for i in 0..4 {
        assert_eq!(row.get::<_, i64>(i), 1)
    }
    db.read().await.batch_execute(r#"ALTER TABLE inbox DROP CONSTRAINT inject_failure;
    INSERT INTO tasks(id,team_id,title,state,thread_id,created_at,updated_at,done_when) VALUES('task','t','Review','in_progress','t','2025','2025','[{"id":"x","what":"ship","by":"review","how":null,"state":"open"}]')"#).await.unwrap();
    let review = json!({"threadId":"t","review":{"title":"Ready","reasoning":[],"taskId":"task"}});
    let first = send(review.clone()).await;
    assert_eq!(first.0, 200, "{first:?}");
    let second = send(review).await;
    assert_eq!(second.0, 200, "{second:?}");
    let verdict = |r: &Value| json!({"threadId":"t","verdict":{"decision":"approve","resolvesMessageId":r["data"]["message"]["id"]}});
    let older = other(verdict(&first.1)).await;
    assert_eq!(older.0, 200, "{older:?}");
    // A verdict on the older card leaves the task in review.
    assert_eq!(
        db.read()
            .await
            .query_one("SELECT state FROM tasks WHERE id='task'", &[])
            .await
            .unwrap()
            .get::<_, &str>(0),
        "review"
    );
    let current = verdict(&second.1);
    assert_eq!(
        send(current.clone()).await.1["problems"][0]["code"],
        "verdict_self"
    );
    let (a, b) = tokio::join!(
        other(current.clone()),
        support::action(addr2, "send_message", Some("other-secret"), current)
    );
    let (win, lose) = if a.0 == 200 { (a, b) } else { (b, a) };
    assert_eq!(win.0, 200, "{win:?}");
    assert_eq!(lose.1["problems"][0]["code"], "verdict_race", "{lose:?}");
    assert!(db.read().await.query_one("SELECT state='done' AND review_message_id IS NULL AND done_when::jsonb->0->>'state'='met' FROM tasks WHERE id='task'",&[]).await.unwrap().get::<_,bool>(0));
    // Distinct first sends must share a direct thread without deduplicating messages.
    let first_send = async |address, i: usize| {
        let input = json!({"recipients":["outsider"],"text":format!("send {i}")});
        let (status, body) = support::action(address, "send_message", Some("secret"), input).await;
        assert_eq!(status, 200, "{body}");
        body["data"]["thread"]["id"].as_str().unwrap().to_owned()
    };
    let (a, b, c, d, e) = tokio::join!(
        first_send(addr, 0),
        first_send(addr2, 1),
        first_send(addr, 2),
        first_send(addr2, 3),
        first_send(addr, 4)
    );
    let row = db
        .read()
        .await
        .query_one(
            "SELECT t.id, count(m.id) FROM threads t LEFT JOIN messages m ON m.thread_id=t.id
         WHERE t.direct_key='me:outsider:user' GROUP BY t.id",
            &[],
        )
        .await
        .unwrap();
    assert_eq!(row.get::<_, i64>(1), 5);
    for id in [a, b, c, d, e] {
        assert_eq!(id, row.get::<_, &str>(0));
    }
    server2.abort();
    server.abort();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn review_lifecycle_retires_run_blocks_unfinished_deps_and_diffs_changes() {
    support::migrated(async |url, schema| {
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
             INSERT INTO users(id,name,kind,role,status,created_at,key_hash,owner_user_id,run,program) VALUES
               ('me','Me','human','member','active','2025',encode(sha256('secret'),'hex'),NULL,false,NULL),
               ('other','Other','human','member','active','2025',encode(sha256('other-secret'),'hex'),NULL,false,NULL),
               ('bot','Bot','ai','agent','active','2025',encode(sha256('bot-secret'),'hex'),'me',false,NULL),
               ('run_owner','Codex for Me','ai','agent','active','2025',encode(sha256('run-secret'),'hex'),'me',true,'codex');
             INSERT INTO teams(id,name,created_at,is_global) VALUES ('t','Team','2025',false);
             INSERT INTO user_teams(user_id,team_id) VALUES ('me','t'),('other','t'),('bot','t'),('run_owner','t');
             INSERT INTO threads(id,participants,created_at,host_kind,host_id,initiator_id,last_active_at) VALUES
               ('thr','[\"me\",\"other\",\"bot\",\"run_owner\"]','2025','team','t','me','2025');
             INSERT INTO tasks(id,team_id,title,state,thread_id,owner_agent_id,created_at,updated_at,done_when,dependencies) VALUES
               ('task_run','t','Run Task','in_progress','thr','run_owner','2025','2025','[{\"id\":\"c1\",\"what\":\"ship\",\"by\":\"review\",\"how\":null,\"state\":\"open\"}]',NULL),
               ('task_agent','t','Agent Task','in_progress','thr','bot','2025','2025','[{\"id\":\"c1\",\"what\":\"ship\",\"by\":\"review\",\"how\":null,\"state\":\"open\"}]',NULL),
               ('dep_open','t','Open Dep','in_progress','thr',NULL,'2025','2025','[]',NULL),
               ('task_dep','t','Blocked Task','in_progress','thr','bot','2025','2025','[{\"id\":\"c1\",\"what\":\"ship\",\"by\":\"review\",\"how\":null,\"state\":\"open\"}]','[\"dep_open\"]');
             INSERT INTO messages(id,sender_id,thread_id,created_at,type,payload,client_key) VALUES
               ('plain_me','me','thr','2025-01-01','plain','{\"text\":\"hello\"}','plain-me'),
               ('redacted_other','other','thr','2025-01-01','plain','{\"text\":\"secret\",\"redacted\":true}','red-other');",
        )
        .await
        .unwrap();
        let db = std::sync::Arc::new(tokio::sync::RwLock::new(db));
        let app =
            hyperidle_server::router(hyperidle_server::Inbox::new(db.clone()), "deployment", "1")
                .unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        // 1. A message may be edited into any kind, a plain one into a card too.
        let (st, hijack) = support::action(
            addr,
            "send_message",
            Some("secret"),
            json!({"threadId":"thr","messageId":"plain_me","review":{"title":"Now a card","reasoning":[]}}),
        )
        .await;
        assert_eq!(st, 200, "{hijack}");
        assert_eq!(hijack["data"]["message"]["type"], "review");

        // 2. Only its author may edit it, redacted or not.
        let (st, not_yours) = support::action(
            addr,
            "send_message",
            Some("secret"),
            json!({"threadId":"thr","messageId":"redacted_other","text":"nope"}),
        )
        .await;
        assert_eq!(st, 422, "{not_yours}");
        assert_eq!(not_yours["problems"][0]["code"], "not_your_message");

        let mut ws_tasks = ws_connect(addr, "secret", &["tasks", "task:task_run"]).await;
        let mut ws_run = ws_connect(addr, "run-secret", &["user:run_owner"]).await;
        let mut ws_bot = ws_connect(addr, "bot-secret", &["user:bot"]).await;

        // 3. Second review on task already in `review`: changes row omits unchanged `state` and records `updatedAt`.
        let (st, r1) = support::action(
            addr,
            "send_message",
            Some("secret"),
            json!({"threadId":"thr","review":{"title":"Round 1","reasoning":[],"taskId":"task_run"}}),
        )
        .await;
        assert_eq!(st, 200, "{r1}");
        let message = next_ws(&mut ws_tasks).await;
        assert_eq!(message["topic"], "task:task_run");
        assert_eq!(message["kind"], "thread.message");
        assert_eq!(next_ws(&mut ws_tasks).await["topic"], "tasks");
        assert_eq!(next_ws(&mut ws_tasks).await["topic"], "task:task_run");

        let (st, r2) = support::action(
            addr,
            "send_message",
            Some("secret"),
            json!({"threadId":"thr","review":{"title":"Round 2","reasoning":[],"taskId":"task_run"}}),
        )
        .await;
        assert_eq!(st, 200, "{r2}");
        let message = next_ws(&mut ws_tasks).await;
        assert_eq!(message["topic"], "task:task_run");
        assert_eq!(message["kind"], "thread.message");
        assert_eq!(next_ws(&mut ws_tasks).await["topic"], "tasks");
        assert_eq!(next_ws(&mut ws_tasks).await["topic"], "task:task_run");
        let r2_id = r2["data"]["message"]["id"].as_str().unwrap();
        let diff_row = db
            .read()
            .await
            .query_one(
                r#"SELECT "before","after" FROM changes WHERE object='task' AND object_id='task_run' ORDER BY at DESC, id DESC LIMIT 1"#,
                &[],
            )
            .await
            .unwrap();
        let before: Value = serde_json::from_str(diff_row.get(0)).unwrap();
        let after: Value = serde_json::from_str(diff_row.get(1)).unwrap();
        assert!(
            before.get("state").is_none(),
            "unchanged state in before: {before}"
        );
        assert!(
            after.get("state").is_none(),
            "unchanged state in after: {after}"
        );
        assert_eq!(after["reviewMessageId"], r2_id);
        assert!(
            after["updatedAt"].is_string(),
            "missing updatedAt in after: {after}"
        );

        // 4. Approving review -> done retires the task's run owner and stages + nudges task_stop.
        db.read().await.batch_execute(r#"INSERT INTO users(id,name,kind,role,status,created_at) VALUES ('system:propagation','System','ai','system','active','2025');
        INSERT INTO tasks(id,team_id,title,state,thread_id,owner_agent_id,created_at,updated_at,dependencies) VALUES ('next','t','Next','hold','thr','bot','2025','2025','["task_run"]')"#).await.unwrap();
        let (st, approved) = support::action(
            addr,
            "send_message",
            Some("other-secret"),
            json!({"threadId":"thr","verdict":{"decision":"approve","resolvesMessageId":r2_id}}),
        )
        .await;
        assert_eq!(st, 200, "{approved}");
        assert_eq!(
            db.read()
                .await
                .query_one("SELECT state FROM tasks WHERE id='next'", &[])
                .await
                .unwrap()
                .get::<_, String>(0),
            "accepted"
        );
        let run_status: String = db
            .read()
            .await
            .query_one("SELECT status FROM users WHERE id='run_owner'", &[])
            .await
            .unwrap()
            .get(0);
        assert_eq!(run_status, "retired");
        let stop_row = db
            .read()
            .await
            .query_one(
                "SELECT id, reason, object_id, key FROM inbox WHERE user_id='run_owner' AND reason='task_stop'",
                &[],
            )
            .await
            .unwrap();
        assert_eq!(stop_row.get::<_, &str>(1), "task_stop");
        assert_eq!(stop_row.get::<_, &str>(2), "task_run");
        assert!(
            stop_row
                .get::<_, &str>(3)
                .starts_with("task-stop:task_run:")
        );
        let nudge = next_ws(&mut ws_run).await;
        assert_eq!(nudge["kind"], "inbox");
        assert_eq!(nudge["data"]["id"], stop_row.get::<_, &str>(0));

        let wake:String=db.read().await.query_one("SELECT id FROM inbox WHERE user_id='bot' AND reason='task_run' AND object_id='next'",&[]).await.unwrap().get(0);
        assert_eq!(next_ws(&mut ws_bot).await["data"]["id"], wake);

        // 5. Agent-submitted review approved by human: runnable agent resumes -> task moves to in_progress (not done) + review_answered nudge.
        let (st, bot_rev) = support::action(
            addr,
            "send_message",
            Some("bot-secret"),
            json!({"threadId":"thr","review":{"title":"Bot Ready","reasoning":[],"taskId":"task_agent"}}),
        )
        .await;
        assert_eq!(st, 200, "{bot_rev}");
        let bot_rev_id = bot_rev["data"]["message"]["id"].as_str().unwrap();
        let (st, bot_ok) = support::action(
            addr,
            "send_message",
            Some("secret"),
            json!({"threadId":"thr","verdict":{"decision":"approve","resolvesMessageId":bot_rev_id}}),
        )
        .await;
        assert_eq!(st, 200, "{bot_ok}");
        let task_agent = db
            .read()
            .await
            .query_one(
                "SELECT state, done_when::jsonb->0->>'state' FROM tasks WHERE id='task_agent'",
                &[],
            )
            .await
            .unwrap();
        assert_eq!(task_agent.get::<_, &str>(0), "in_progress");
        assert_eq!(task_agent.get::<_, &str>(1), "met");
        let bot_nudge = next_ws(&mut ws_bot).await;
        assert_eq!(bot_nudge["kind"], "inbox");

        // 6. A task that waits on a dependency cannot go back to work. The verdict
        // and the withdrawal stay all the same, and only the task edit is refused.
        let card = async || {
            let (st, card) = support::action(
                addr,
                "send_message",
                Some("bot-secret"),
                json!({"threadId":"thr","review":{"title":"Blocked","reasoning":[],"taskId":"task_dep"}}),
            )
            .await;
            assert_eq!(st, 200, "{card}");
            card["data"]["message"]["id"].as_str().unwrap().to_owned()
        };
        let task_dep = async || {
            let row = db
                .read()
                .await
                .query_one(
                    "SELECT state, review_message_id FROM tasks WHERE id='task_dep'",
                    &[],
                )
                .await
                .unwrap();
            (row.get::<_, String>(0), row.get::<_, Option<String>>(1))
        };
        let rejected = card().await;
        let (st, rej) = support::action(
            addr,
            "send_message",
            Some("secret"),
            json!({"threadId":"thr","verdict":{"decision":"reject","resolvesMessageId":rejected,"note":"Fix it"}}),
        )
        .await;
        assert_eq!(st, 200, "{rej}");
        assert_eq!(task_dep().await, ("review".into(), Some(rejected.clone())));
        // The task still waited on the card, so its asker was told it was answered.
        assert_eq!(next_ws(&mut ws_bot).await["kind"], "inbox");

        let withdrawn = card().await;
        let (st, wd) = support::action(
            addr,
            "send_message",
            Some("bot-secret"),
            json!({"threadId":"thr","messageId":withdrawn,"text":"Withdrawn"}),
        )
        .await;
        assert_eq!(st, 200, "{wd}");
        assert_eq!(wd["data"]["message"]["type"], "plain");
        assert_eq!(task_dep().await, ("review".into(), Some(withdrawn.clone())));

        // Once the dependency finishes, a withdrawal moves the task.
        db.read()
            .await
            .execute("UPDATE tasks SET state='done' WHERE id='dep_open'", &[])
            .await
            .unwrap();
        let last = card().await;
        let (st, wd_ok) = support::action(
            addr,
            "send_message",
            Some("bot-secret"),
            json!({"threadId":"thr","messageId":last,"text":"Withdrawn"}),
        )
        .await;
        assert_eq!(st, 200, "{wd_ok}");
        assert_eq!(task_dep().await, ("in_progress".into(), None));

        server.abort();
    });
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn system_actor_run_header_document_anchor_and_ws_projection() {
    support::migrated(async |url, schema| {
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
             INSERT INTO users(id,name,kind,role,status,created_at,key_hash,owner_user_id) VALUES
               ('me','Me','human','member','active','2025',encode(sha256('secret'),'hex'),NULL),
               ('other','Other','human','member','active','2025',encode(sha256('other-secret'),'hex'),NULL),
               ('outsider','Outsider','human','member','active','2025',encode(sha256('outsider-secret'),'hex'),NULL),
               ('bot','Bot','ai','agent','active','2025',encode(sha256('bot-secret'),'hex'),'me'),
               ('system:propagation','HyperIdle','ai','system','active','2025',encode(sha256('sys-secret'),'hex'),NULL);
             INSERT INTO teams(id,name,created_at,is_global) VALUES ('t','Team','2025',false);
             INSERT INTO user_teams(user_id,team_id) VALUES ('me','t'),('other','t'),('bot','t');
             INSERT INTO documents(id,scope_kind,scope_id,title,body,format,status,version,slot,updated_by,created_at,updated_at) VALUES
               ('priv_doc','user','me','Secret Doc','Hello world','markdown','active',1,'ordinary','me','2025','2025');
             INSERT INTO threads(id,participants,created_at,host_kind,host_id,initiator_id,last_active_at) VALUES
               ('dm','[\"me\",\"other\"]','2025','user','me','me','2025'),
               ('doc_thr','[\"me\"]','2025','document','priv_doc','me','2025'),
               ('team_thr','[\"other\"]','2025','team','t','other','2025');
             INSERT INTO tasks(id,team_id,title,state,thread_id,created_at,updated_at,done_when) VALUES
               ('done_task','t','Shipped','done','dm','2025','2025','[]');",
        )
        .await
        .unwrap();
        let db = std::sync::Arc::new(tokio::sync::RwLock::new(db));
        let app =
            hyperidle_server::router(hyperidle_server::Inbox::new(db.clone()), "deployment", "1")
                .unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        // 1. system:propagation may post to a DM and a private document thread without joining participants.
        let (st, sys_dm) = support::action(
            addr,
            "send_message",
            Some("sys-secret"),
            json!({"threadId":"dm","text":"System notice"}),
        )
        .await;
        assert_eq!(st, 200, "{sys_dm}");
        assert_eq!(sys_dm["data"]["thread"]["members"], json!(["me", "other"]));

        let (st, sys_doc) = support::action(
            addr,
            "send_message",
            Some("sys-secret"),
            json!({"threadId":"doc_thr","text":"Doc notice"}),
        )
        .await;
        assert_eq!(st, 200, "{sys_doc}");
        assert_eq!(sys_doc["data"]["thread"]["members"], json!(["me"]));

        // 2. system:propagation posting a document-anchored comment on a private doc returns 422 anchor_needs_review (not 500).
        let (st, sys_anchor) = support::action(
            addr,
            "send_message",
            Some("sys-secret"),
            json!({
                "threadId": "doc_thr",
                "text": "Comment",
                "anchor": {"id": "a1", "part": "priv_doc", "label": "L", "spot": {"kind": "range", "start": 0, "end": 5}}
            }),
        )
        .await;
        assert_eq!(st, 422, "{sys_anchor}");
        assert_eq!(sys_anchor["problems"][0]["code"], "anchor_needs_review");

        // 3. A card for a done task stays, whoever sends it; the task stays done.
        let (st, sys_rev) = support::action(
            addr,
            "send_message",
            Some("sys-secret"),
            json!({"threadId":"dm","review":{"title":"Shipped","reasoning":[],"taskId":"done_task"}}),
        )
        .await;
        assert_eq!(st, 200, "{sys_rev}");
        let (st, human_rev) = support::action(
            addr,
            "send_message",
            Some("secret"),
            json!({"threadId":"dm","review":{"title":"Too late","reasoning":[],"taskId":"done_task"}}),
        )
        .await;
        assert_eq!(st, 200, "{human_rev}");
        assert_eq!(
            db.read()
                .await
                .query_one("SELECT state FROM tasks WHERE id='done_task'", &[])
                .await
                .unwrap()
                .get::<_, String>(0),
            "done"
        );

        // 4. X-HyperIdle-Run with empty threadId normalizes to null and falls back to soleHumanForAgent.
        let (st, fallback) = support::raw_path(
            addr,
            "POST",
            "/api/actions/send_message",
            &[
                ("Content-Type", "application/json"),
                ("X-API-Key", "bot-secret"),
                ("X-HyperIdle-Run", r#"{"sessionId":"s1","threadId":""}"#),
            ],
            &json!({"text":"Hi human"}).to_string(),
        )
        .await;
        assert_eq!(st, 200, "{fallback}");
        assert_eq!(fallback["data"]["thread"]["hostKind"], "agent");
        assert_eq!(fallback["data"]["thread"]["hostId"], "bot");
        assert_eq!(fallback["data"]["thread"]["members"], json!(["bot", "me"]));

        // 5. WS global projection: thread:<id> carries full payload; conversations strips payload on both create and overwrite, keeping members.
        let mut ws_thread = ws_connect(addr, "other-secret", &["thread:team_thr"]).await;
        let mut ws_global = ws_connect(addr, "outsider-secret", &["conversations"]).await;

        let (st, sent) = support::action(
            addr,
            "send_message",
            Some("secret"),
            json!({"threadId":"team_thr","text":"top secret body"}),
        )
        .await;
        assert_eq!(st, 200, "{sent}");
        let msg_id = sent["data"]["message"]["id"].as_str().unwrap();

        let t_evt = next_ws(&mut ws_thread).await;
        assert_eq!(t_evt["kind"], "thread.message");
        assert_eq!(t_evt["data"]["after"]["payload"]["text"], "top secret body");

        let g_evt = next_ws(&mut ws_global).await;
        assert_eq!(g_evt["kind"], "thread.message");
        assert!(g_evt["data"]["before"].is_null());
        assert_eq!(
            g_evt["data"]["after"],
            json!({"threadId":"team_thr","messageId":msg_id,"senderId":"me","members":["other","me"]})
        );
        assert!(!g_evt.to_string().contains("top secret body"));

        let (st, edited) = support::action(
            addr,
            "send_message",
            Some("secret"),
            json!({"threadId":"team_thr","messageId":msg_id,"text":"edited secret body"}),
        )
        .await;
        assert_eq!(st, 200, "{edited}");

        let t_edit = next_ws(&mut ws_thread).await;
        assert_eq!(
            t_edit["data"]["before"]["payload"]["text"],
            "top secret body"
        );
        assert_eq!(
            t_edit["data"]["after"]["payload"]["text"],
            "edited secret body"
        );

        let g_edit = next_ws(&mut ws_global).await;
        assert_eq!(g_edit["kind"], "thread.message");
        assert_eq!(
            g_edit["data"]["before"],
            json!({"threadId":"team_thr","messageId":msg_id,"senderId":"me"})
        );
        assert_eq!(
            g_edit["data"]["after"],
            json!({"threadId":"team_thr","messageId":msg_id,"senderId":"me"})
        );
        assert!(!g_edit.to_string().contains("secret body"));

        server.abort();
    });
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn approved_review_releases_ready_dependents_alone_and_in_races() {
    support::migrated(async |url, schema| {
        let (db, conn) = url
            .parse::<tokio_postgres::Config>()
            .unwrap()
            .dbname(schema)
            .connect(tokio_postgres::NoTls)
            .await
            .unwrap();
        tokio::spawn(conn);
        db.batch_execute(
            r#"SET search_path=public;
               INSERT INTO users(id,name,kind,role,status,created_at,key_hash,owner_user_id,run,program) VALUES
                 ('me','Me','human','member','active','2025',encode(sha256('secret'),'hex'),NULL,false,NULL),
                 ('other','Other','human','member','active','2025',encode(sha256('other-secret'),'hex'),NULL,false,NULL),
                 ('bot','Bot','ai','agent','active','2025',encode(sha256('bot-secret'),'hex'),'me',false,NULL),
                 ('run_a','Codex','ai','agent','active','2025',encode(sha256('run-secret'),'hex'),'me',true,'codex'),
                 ('system:propagation','HyperIdle','ai','system','active','2025',NULL,NULL,false,NULL);
               INSERT INTO teams(id,name,created_at,is_global) VALUES ('t','Team','2025',false);
               INSERT INTO user_teams(user_id,team_id) VALUES ('me','t'),('other','t'),('bot','t'),('run_a','t');
               INSERT INTO threads(id,participants,created_at,host_kind,host_id,initiator_id,last_active_at) VALUES
                 ('thr','["me","other","bot","run_a"]','2025','team','t','me','2025');
               INSERT INTO tasks(id,team_id,title,state,thread_id,owner_agent_id,created_at,updated_at,done_when,dependencies,paused) VALUES
                 ('a','t','A','in_progress','thr','run_a','2025','2025','[{"id":"c1","what":"ship","by":"review","how":null,"state":"open"}]',NULL,NULL),
                 ('open_dep','t','Open','in_progress','thr',NULL,'2025','2025','[]',NULL,NULL),
                 ('ready','t','Ready','hold','thr','bot','2025','2025','[]','["a"]',NULL),
                 ('paused_hold','t','PausedHold','hold','thr','bot','2025','2025','[]','["a"]','hold'),
                 ('paused_stop','t','PausedStop','hold','thr','bot','2025','2025','[]','["a"]','stopped'),
                 ('unready','t','Unready','hold','thr','bot','2025','2025','[]','["a","open_dep"]',NULL),
                 ('prefix','t','Prefix','hold','thr','bot','2025','2025','[]','["aa"]',NULL),
                 ('proposed_dep','t','Proposed','proposed','thr','bot','2025','2025','[]','["a"]',NULL),
                 ('ra','t','RA','in_progress','thr',NULL,'2025','2025','[{"id":"c1","what":"ship","by":"review","how":null,"state":"open"}]',NULL,NULL),
                 ('rb','t','RB','in_progress','thr',NULL,'2025','2025','[]',NULL,NULL),
                 ('join_wait','t','JoinWait','hold','thr','bot','2025','2025','[]','["ra","rb"]',NULL),
                 ('rc','t','RC','in_progress','thr',NULL,'2025','2025','[{"id":"c1","what":"ship","by":"review","how":null,"state":"open"}]',NULL,NULL),
                 ('solo_wait','t','SoloWait','hold','thr','bot','2025','2025','[]','["rc"]',NULL);"#,
        )
        .await
        .unwrap();
        let db = std::sync::Arc::new(tokio::sync::RwLock::new(db));
        let app =
            hyperidle_server::router(hyperidle_server::Inbox::new(db.clone()), "deployment", "1")
                .unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr1 = listener.local_addr().unwrap();
        let server1 = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let (db2, conn2) = url
            .parse::<tokio_postgres::Config>()
            .unwrap()
            .dbname(schema)
            .connect(tokio_postgres::NoTls)
            .await
            .unwrap();
        tokio::spawn(conn2);
        let app2 = hyperidle_server::router(
            hyperidle_server::Inbox::new(std::sync::Arc::new(tokio::sync::RwLock::new(db2))),
            "deployment",
            "1",
        )
        .unwrap();
        let listener2 = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr2 = listener2.local_addr().unwrap();
        let server2 = tokio::spawn(async move { axum::serve(listener2, app2).await.unwrap() });

        let mut ws_bot = ws_connect(addr1, "bot-secret", &["user:bot"]).await;

        // A wake that fails takes back the freeing of the dependent, not the verdict.
        let (st, rev_a) = support::action(
            addr1,
            "send_message",
            Some("secret"),
            json!({"threadId":"thr","review":{"title":"Ship A","reasoning":[],"taskId":"a"}}),
        )
        .await;
        assert_eq!(st, 200, "{rev_a}");
        let rev_a_id = rev_a["data"]["message"]["id"].as_str().unwrap();

        db.read()
            .await
            .batch_execute(
                "ALTER TABLE inbox ADD CONSTRAINT fail_wake CHECK(reason<>'task_run') NOT VALID",
            )
            .await
            .unwrap();
        let (st, ok) = support::action(
            addr1,
            "send_message",
            Some("other-secret"),
            json!({"threadId":"thr","verdict":{"decision":"approve","resolvesMessageId":rev_a_id}}),
        )
        .await;
        assert_eq!(st, 200, "{ok}");
        let kept = db
            .read()
            .await
            .query_one(
                "SELECT a.state='done', u.status='retired', r.state='hold',
                        NOT EXISTS(SELECT 1 FROM task_dispatch_attempts WHERE task_id='ready'),
                        NOT EXISTS(SELECT 1 FROM inbox WHERE object_id='ready')
                 FROM tasks a, users u, tasks r
                 WHERE a.id='a' AND u.id='run_a' AND r.id='ready'",
                &[],
            )
            .await
            .unwrap();
        for i in 0..5 {
            assert!(kept.get::<_, bool>(i), "invariant {i} violated");
        }
        expect_no_ws(&mut ws_bot).await;

        // Without the fault, finishing 'a' again releases ONLY the ready unpaused hold dependent once.
        db.read()
            .await
            .batch_execute(
                "ALTER TABLE inbox DROP CONSTRAINT fail_wake;
                 UPDATE tasks SET state='in_progress' WHERE id='a'",
            )
            .await
            .unwrap();
        let (st, ok) = support::action(
            addr1,
            "edit_task",
            Some("secret"),
            json!({"id":"a","state":"done"}),
        )
        .await;
        assert_eq!(st, 200, "{ok}");
        let state = async |id: &str| {
            db.read()
                .await
                .query_one("SELECT state FROM tasks WHERE id=$1", &[&id])
                .await
                .unwrap()
                .get::<_, String>(0)
        };
        assert_eq!(state("a").await, "done");
        assert_eq!(state("ready").await, "accepted");
        for id in ["paused_hold", "paused_stop", "unready", "prefix"] {
            assert_eq!(state(id).await, "hold", "{id} must remain on hold");
        }
        assert_eq!(state("proposed_dep").await, "proposed");
        let ready_attempts: i64 = db
            .read()
            .await
            .query_one(
                "SELECT count(*) FROM task_dispatch_attempts WHERE task_id='ready' AND occasion='retry'",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(ready_attempts, 1);
        let ready_wake: String = db
            .read()
            .await
            .query_one(
                "SELECT i.id FROM inbox i JOIN changes c ON c.id=i.change_id
                 WHERE i.user_id='bot' AND i.reason='task_run' AND i.object_id='ready' AND c.actor='system:propagation'",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(next_ws(&mut ws_bot).await["data"]["id"], ready_wake);
        expect_no_ws(&mut ws_bot).await;

        // Competing connections: review approval on 'ra' racing with edit_task done on 'rb' releases 'join_wait' once.
        let (st, rev_ra) = support::action(
            addr1,
            "send_message",
            Some("secret"),
            json!({"threadId":"thr","review":{"title":"Ship RA","reasoning":[],"taskId":"ra"}}),
        )
        .await;
        assert_eq!(st, 200, "{rev_ra}");
        let rev_ra_id = rev_ra["data"]["message"]["id"].as_str().unwrap();
        let (r1, r2) = tokio::join!(
            support::action(
                addr1,
                "send_message",
                Some("other-secret"),
                json!({"threadId":"thr","verdict":{"decision":"approve","resolvesMessageId":rev_ra_id}}),
            ),
            support::action(
                addr2,
                "edit_task",
                Some("secret"),
                json!({"id":"rb","state":"done"}),
            ),
        );
        assert_eq!(r1.0, 200, "{r1:?}");
        assert_eq!(r2.0, 200, "{r2:?}");
        assert_eq!(state("join_wait").await, "accepted");
        let join_counts = db
            .read()
            .await
            .query_one(
                "SELECT (SELECT count(*) FROM task_dispatch_attempts WHERE task_id='join_wait' AND occasion='retry'),
                        (SELECT count(*) FROM inbox WHERE user_id='bot' AND reason='task_run' AND object_id='join_wait')",
                &[],
            )
            .await
            .unwrap();
        assert_eq!(join_counts.get::<_, i64>(0), 1);
        assert_eq!(join_counts.get::<_, i64>(1), 1);

        // Competing connections: review approval on 'rc' racing with edit_task done on 'rc' releases 'solo_wait' once.
        let (st, rev_rc) = support::action(
            addr1,
            "send_message",
            Some("secret"),
            json!({"threadId":"thr","review":{"title":"Ship RC","reasoning":[],"taskId":"rc"}}),
        )
        .await;
        assert_eq!(st, 200, "{rev_rc}");
        let rev_rc_id = rev_rc["data"]["message"]["id"].as_str().unwrap();
        let (r1, r2) = tokio::join!(
            support::action(
                addr1,
                "send_message",
                Some("other-secret"),
                json!({"threadId":"thr","verdict":{"decision":"approve","resolvesMessageId":rev_rc_id}}),
            ),
            support::action(
                addr2,
                "edit_task",
                Some("secret"),
                json!({"id":"rc","state":"done"}),
            ),
        );
        assert_eq!(r1.0, 200, "{r1:?}");
        assert_eq!(r2.0, 200, "{r2:?}");
        assert_eq!(state("solo_wait").await, "accepted");
        let solo_counts = db
            .read()
            .await
            .query_one(
                "SELECT (SELECT count(*) FROM task_dispatch_attempts WHERE task_id='solo_wait' AND occasion='retry'),
                        (SELECT count(*) FROM inbox WHERE user_id='bot' AND reason='task_run' AND object_id='solo_wait')",
                &[],
            )
            .await
            .unwrap();
        assert_eq!(solo_counts.get::<_, i64>(0), 1);
        assert_eq!(solo_counts.get::<_, i64>(1), 1);

        server2.abort();
        server1.abort();
    });
}
