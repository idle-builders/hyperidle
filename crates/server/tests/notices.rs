#[path = "support/sockets.rs"]
mod sockets;
use sockets::*;
mod support;
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::net::TcpListener;
use tokio::sync::RwLock;
use tokio_postgres::Client;

struct Harness {
    db: Arc<RwLock<Client>>,
    addr: SocketAddr,
    server: tokio::task::JoinHandle<()>,
}

impl Drop for Harness {
    fn drop(&mut self) {
        self.server.abort();
    }
}

async fn boot(url: &str, schema: &str, seed: &str) -> Harness {
    let (db, conn) = url
        .parse::<tokio_postgres::Config>()
        .unwrap()
        .dbname(schema)
        .connect(tokio_postgres::NoTls)
        .await
        .unwrap();
    tokio::spawn(conn);
    db.batch_execute(&format!("SET search_path=public;\n{seed}"))
        .await
        .unwrap();
    let db = Arc::new(RwLock::new(db));
    let inbox = hyperidle_server::Inbox::new(db.clone());
    let app = hyperidle_server::router(inbox, "deployment", "1").unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    Harness { db, addr, server }
}

async fn inbox_for(db: &Arc<RwLock<Client>>, user: &str) -> Vec<(String, String, Option<String>)> {
    db.read()
        .await
        .query(
            "SELECT id, reason, follow_id FROM inbox WHERE user_id=$1 ORDER BY created_at, id",
            &[&user],
        )
        .await
        .unwrap()
        .into_iter()
        .map(|r| (r.get(0), r.get(1), r.get(2)))
        .collect()
}

async fn clear_inbox(db: &Arc<RwLock<Client>>) {
    db.read()
        .await
        .execute("DELETE FROM inbox", &[])
        .await
        .unwrap();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn notices() {
    support::migrated(exercise_core_and_rollback);
}

async fn exercise_core_and_rollback(url: &str, schema: &str) {
    let h = boot(
        url,
        schema,
        "INSERT INTO users(id,name,kind,role,status,created_at,key_hash) VALUES
           ('me','Me','human','member','active','2025',encode(sha256('secret'),'hex')),
           ('other','Other','human','member','active','2025',encode(sha256('other-secret'),'hex')),
           ('paused_u','Paused','human','member','active','2025',encode(sha256('paused-secret'),'hex')),
           ('future_u','Future','human','member','active','2025',encode(sha256('future-secret'),'hex')),
           ('agent','Writer','ai','agent','active','2025',encode(sha256('runner-secret'),'hex')),
           ('sys','System','ai','system','active','2025',NULL),
           ('system:propagation','HyperIdle','ai','system','active','2025',NULL);
         INSERT INTO teams(id,name,created_at,is_global) VALUES ('t','Team','2025',false);
         INSERT INTO user_teams(user_id,team_id) VALUES
           ('me','t'),('other','t'),('paused_u','t'),('future_u','t'),('agent','t');
         INSERT INTO follows(id,user_id,event,object_id,paused,created_at,updated_at) VALUES
           ('f-me-tc','me','task.created',NULL,false,'2020','2020'),
           ('f-other-tc','other','task.created',NULL,false,'2020','2020'),
           ('f-paused-tc','paused_u','task.created',NULL,true,'2020','2020'),
           ('f-future-tc','future_u','task.created',NULL,false,'9999','9999'),
           ('f-agent-tc','agent','task.created',NULL,false,'2020','2020');",
    )
    .await;

    let mut ws_other = ws_connect(h.addr, "other-secret", &["user:other"]).await;
    let mut ws_me = ws_connect(h.addr, "secret", &["user:me"]).await;
    let task =
        async |key: &str, body: Value| support::action(h.addr, "edit_task", Some(key), body).await;

    // 1. Human creates task -> broad follow fires for 'other' only; actor 'me', paused, future, and AI get nothing;
    //    auto-follow ('task.changed', object_id=task) is created for human actor 'me'.
    let created = task("secret", json!({"title":"Draft","teamId":"t"})).await;
    assert_eq!(created.0, 200, "{created:?}");
    let task_id = created.1["data"]["task"]["id"].as_str().unwrap().to_owned();
    let rows =
        h.db.read()
            .await
            .query(
                "SELECT i.id, f.id FROM inbox i
         JOIN changes c ON c.id=i.change_id
         JOIN follows f ON f.object_id=c.object_id AND f.user_id='me' AND f.event='task.changed'
           AND NOT f.paused AND f.created_at=c.at AND f.updated_at=c.at
         WHERE i.key='change:'||c.id AND i.reason='follow' AND i.follow_id='f-other-tc'
           AND i.user_id='other' AND i.object_id=c.object_id AND i.created_at=c.at",
                &[],
            )
            .await
            .unwrap();
    assert_eq!(rows.len(), 1);
    let auto_follow_id: String = rows[0].get(1);
    let frame = next_ws(&mut ws_other).await;
    assert_eq!(frame["type"], "update");
    assert_eq!(frame["topic"], "user:other");
    assert_eq!(frame["kind"], "inbox");
    assert_eq!(frame["data"]["id"], rows[0].get::<_, String>(0));
    expect_no_ws(&mut ws_me).await;
    assert_eq!(
        h.db.read()
            .await
            .query_one("SELECT count(*) FROM inbox", &[])
            .await
            .unwrap()
            .get::<_, i64>(0),
        1,
        "actor, paused, future, and AI must not receive notices"
    );

    // 2. AI agent creates task -> NO auto-follow inserted for AI; human follower 'other' still notified.
    let agent_task = task("runner-secret", json!({"title":"AgentTask","teamId":"t"})).await;
    assert_eq!(agent_task.0, 200, "{agent_task:?}");
    let agent_task_id = agent_task.1["data"]["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let agent_follows: i64 =
        h.db.read()
            .await
            .query_one(
                "SELECT count(*) FROM follows WHERE user_id='agent' AND object_id=$1",
                &[&agent_task_id],
            )
            .await
            .unwrap()
            .get(0);
    assert_eq!(agent_follows, 0, "AI task creator must not get auto-follow");
    let frame = next_ws(&mut ws_other).await;
    assert_eq!(frame["kind"], "inbox");
    let frame = next_ws(&mut ws_me).await;
    assert_eq!(frame["kind"], "inbox");

    // 3. Auto-follow & scoped follow require unpaused 'followed.changed'; paused/other-object scoped do not fire.
    clear_inbox(&h.db).await;
    h.db.read()
        .await
        .batch_execute(&format!(
            "UPDATE follows SET created_at='2020' WHERE id='{auto_follow_id}';
             INSERT INTO follows(id,user_id,event,object_id,paused,created_at,updated_at) VALUES
               ('f-me-gate','me','followed.changed',NULL,true,'2020','2020'),
               ('f-other-gate','other','followed.changed',NULL,false,'2020','2020'),
               ('f-other-wrong','other','task.changed','{agent_task_id}',false,'2020','2020'),
               ('f-other-scoped','other','task.changed','{task_id}',true,'2020','2020');"
        ))
        .await
        .unwrap();

    // Gate paused for 'me' -> auto-follow stays silent.
    let res = task("other-secret", json!({"id": task_id, "title": "V2"})).await;
    assert_eq!(res.0, 200, "{res:?}");
    assert!(inbox_for(&h.db, "me").await.is_empty());
    expect_no_ws(&mut ws_me).await;

    // Unpause gate for 'me' -> actor editing own task still gets nothing; 'other' editing notifies 'me' via auto-follow.
    h.db.read()
        .await
        .execute("UPDATE follows SET paused=false WHERE id='f-me-gate'", &[])
        .await
        .unwrap();
    let res = task("secret", json!({"id": task_id, "title": "V3"})).await;
    assert_eq!(res.0, 200, "{res:?}");
    assert!(inbox_for(&h.db, "me").await.is_empty());
    assert!(
        inbox_for(&h.db, "other").await.is_empty(),
        "paused scoped and wrong-object scoped must not fire"
    );
    expect_no_ws(&mut ws_me).await;
    expect_no_ws(&mut ws_other).await;

    let res = task("other-secret", json!({"id": task_id, "title": "V4"})).await;
    assert_eq!(res.0, 200, "{res:?}");
    let me_rows = inbox_for(&h.db, "me").await;
    assert_eq!(me_rows.len(), 1);
    assert_eq!(me_rows[0].2.as_deref(), Some(auto_follow_id.as_str()));
    assert_eq!(next_ws(&mut ws_me).await["data"]["id"], me_rows[0].0);

    // 4. Scoped follow vs broad follow vs paused gate vs duplicate deduplication.
    clear_inbox(&h.db).await;
    h.db.read()
        .await
        .batch_execute(
            "UPDATE follows SET paused=false WHERE id='f-other-scoped';
             INSERT INTO follows(id,user_id,event,object_id,paused,created_at,updated_at) VALUES
               ('f-other-broad','other','task.changed',NULL,true,'2020-01-02','2020-01-02');",
        )
        .await
        .unwrap();
    // Active scoped + active gate + paused broad -> scoped fires.
    let res = task("secret", json!({"id": task_id, "title": "V5"})).await;
    assert_eq!(res.0, 200, "{res:?}");
    let other_rows = inbox_for(&h.db, "other").await;
    assert_eq!(other_rows.len(), 1);
    assert_eq!(other_rows[0].2.as_deref(), Some("f-other-scoped"));
    assert_eq!(next_ws(&mut ws_other).await["data"]["id"], other_rows[0].0);

    // Pause gate -> scoped stops firing.
    clear_inbox(&h.db).await;
    h.db.read()
        .await
        .execute(
            "UPDATE follows SET paused=true WHERE id='f-other-gate'",
            &[],
        )
        .await
        .unwrap();
    let res = task("secret", json!({"id": task_id, "title": "V6"})).await;
    assert_eq!(res.0, 200, "{res:?}");
    assert!(inbox_for(&h.db, "other").await.is_empty());
    expect_no_ws(&mut ws_other).await;

    // Unpause broad while gate stays paused -> broad still fires without followed.changed.
    h.db.read()
        .await
        .execute(
            "UPDATE follows SET paused=false WHERE id='f-other-broad'",
            &[],
        )
        .await
        .unwrap();
    let res = task("secret", json!({"id": task_id, "title": "V7"})).await;
    assert_eq!(res.0, 200, "{res:?}");
    let other_rows = inbox_for(&h.db, "other").await;
    assert_eq!(other_rows.len(), 1);
    assert_eq!(other_rows[0].2.as_deref(), Some("f-other-broad"));
    assert_eq!(next_ws(&mut ws_other).await["data"]["id"], other_rows[0].0);

    // Unpause gate too -> BOTH match, one row and one WS frame, named after the earlier follow.
    clear_inbox(&h.db).await;
    h.db.read()
        .await
        .batch_execute(
            "UPDATE follows SET paused=false WHERE id='f-other-gate';
             UPDATE follows SET paused=true WHERE id='f-other-scoped';
             UPDATE follows SET paused=false WHERE id='f-other-scoped';",
        )
        .await
        .unwrap();
    let res = task("secret", json!({"id": task_id, "title": "V8"})).await;
    assert_eq!(res.0, 200, "{res:?}");
    let other_rows = inbox_for(&h.db, "other").await;
    assert_eq!(other_rows.len(), 1);
    assert_eq!(other_rows[0].2.as_deref(), Some("f-other-scoped"));
    assert_eq!(next_ws(&mut ws_other).await["data"]["id"], other_rows[0].0);
    expect_no_ws(&mut ws_other).await;

    // 5. Durable rollback: inbox failure rolls back task, change, outbox event, auto-follow, and inbox, with no WS frame.
    let counts = async || -> (i64, i64, i64, i64, i64) {
        let r =
            h.db.read()
                .await
                .query_one(
                    "SELECT (SELECT count(*) FROM tasks),
                        (SELECT count(*) FROM changes),
                        (SELECT count(*) FROM pending_workflow_events),
                        (SELECT count(*) FROM follows),
                        (SELECT count(*) FROM inbox)",
                    &[],
                )
                .await
                .unwrap();
        (r.get(0), r.get(1), r.get(2), r.get(3), r.get(4))
    };
    let before = counts().await;
    h.db.read()
        .await
        .batch_execute(
            "ALTER TABLE inbox ADD CONSTRAINT fail_notice CHECK(reason<>'follow') NOT VALID",
        )
        .await
        .unwrap();
    assert_eq!(
        task("secret", json!({"title":"Rollback","teamId":"t"}))
            .await
            .0,
        500
    );
    expect_no_ws(&mut ws_other).await;
    expect_no_ws(&mut ws_me).await;
    assert_eq!(
        counts().await,
        before,
        "failed notice must roll back entire tx"
    );
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn personal_reasons_win_over_duplicates_and_respect_paused_and_edits() {
    support::migrated(exercise_personal_reasons);
}

async fn exercise_personal_reasons(url: &str, schema: &str) {
    let h = boot(
        url,
        schema,
        "INSERT INTO users(id,name,kind,role,status,created_at,key_hash) VALUES
           ('me','Me','human','member','active','2025',encode(sha256('secret'),'hex')),
           ('other','Other','human','member','active','2025',encode(sha256('other-secret'),'hex')),
           ('third','Third','human','member','active','2025',encode(sha256('third-secret'),'hex'));
         INSERT INTO teams(id,name,created_at,is_global) VALUES ('t','Team','2025',false);
         INSERT INTO user_teams(user_id,team_id) VALUES ('me','t'),('other','t'),('third','t');
         INSERT INTO follows(id,user_id,event,object_id,paused,created_at,updated_at) VALUES
           ('f-me-started','me','started.done_or_stuck',NULL,false,'2020','2020'),
           ('f-me-tc-broad','me','task.changed',NULL,false,'2020','2020'),
           ('f-me-gate','me','followed.changed',NULL,false,'2020','2020'),
           ('f-other-mention','other','mention.of_me',NULL,false,'2020','2020'),
           ('f-other-rev','other','review.raised_for_me',NULL,false,'2020','2020'),
           ('f-other-msg-broad','other','thread.message',NULL,false,'2020','2020'),
           ('f-other-gate','other','followed.changed',NULL,false,'2020','2020'),
           ('f-third-rev','third','review.raised_for_me',NULL,false,'2020','2020');",
    )
    .await;

    let mut ws_me = ws_connect(h.addr, "secret", &["user:me"]).await;
    let mut ws_other = ws_connect(h.addr, "other-secret", &["user:other"]).await;
    let mut ws_third = ws_connect(h.addr, "third-secret", &["user:third"]).await;

    // --- started.done_or_stuck ---
    let created = support::action(
        h.addr,
        "edit_task",
        Some("secret"),
        json!({"title":"Ship","teamId":"t"}),
    )
    .await;
    assert_eq!(created.0, 200, "{created:?}");
    let t1 = created.1["data"]["task"]["id"].as_str().unwrap().to_owned();
    h.db.read()
        .await
        .execute(
            "UPDATE follows SET created_at='2020-01-02' WHERE user_id='me' AND object_id=$1",
            &[&t1],
        )
        .await
        .unwrap();

    // Non-terminal transitions (proposed -> accepted -> in_progress) use broad task.changed, NOT started.done_or_stuck.
    let res = support::action(
        h.addr,
        "edit_task",
        Some("other-secret"),
        json!({"id": t1, "state": "accepted"}),
    )
    .await;
    assert_eq!(res.0, 200, "{res:?}");
    let rows = inbox_for(&h.db, "me").await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].2.as_deref(), Some("f-me-tc-broad"));
    assert_eq!(next_ws(&mut ws_me).await["data"]["id"], rows[0].0);

    clear_inbox(&h.db).await;
    let res = support::action(
        h.addr,
        "edit_task",
        Some("other-secret"),
        json!({"id": t1, "state": "in_progress"}),
    )
    .await;
    assert_eq!(res.0, 200, "{res:?}");
    let rows = inbox_for(&h.db, "me").await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].2.as_deref(), Some("f-me-tc-broad"));
    assert_eq!(next_ws(&mut ws_me).await["data"]["id"], rows[0].0);

    // Entering blocked -> started.done_or_stuck wins over broad + scoped auto-follow (1 row, 1 WS frame).
    clear_inbox(&h.db).await;
    let res = support::action(
        h.addr,
        "edit_task",
        Some("other-secret"),
        json!({"id": t1, "state": "blocked"}),
    )
    .await;
    assert_eq!(res.0, 200, "{res:?}");
    let rows = inbox_for(&h.db, "me").await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].2.as_deref(), Some("f-me-started"));
    assert_eq!(next_ws(&mut ws_me).await["data"]["id"], rows[0].0);
    expect_no_ws(&mut ws_me).await;

    // Entering done -> started.done_or_stuck wins again (even when followed.changed is paused).
    clear_inbox(&h.db).await;
    h.db.read()
        .await
        .execute("UPDATE follows SET paused=true WHERE id='f-me-gate'", &[])
        .await
        .unwrap();
    let res = support::action(
        h.addr,
        "edit_task",
        Some("other-secret"),
        json!({"id": t1, "state": "done"}),
    )
    .await;
    assert_eq!(res.0, 200, "{res:?}");
    let rows = inbox_for(&h.db, "me").await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].2.as_deref(), Some("f-me-started"));
    assert_eq!(next_ws(&mut ws_me).await["data"]["id"], rows[0].0);

    // Editing while already done does NOT re-fire started.done_or_stuck; falls back to broad task.changed.
    clear_inbox(&h.db).await;
    let res = support::action(
        h.addr,
        "edit_task",
        Some("other-secret"),
        json!({"id": t1, "title": "Ship renamed"}),
    )
    .await;
    assert_eq!(res.0, 200, "{res:?}");
    let rows = inbox_for(&h.db, "me").await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].2.as_deref(), Some("f-me-tc-broad"));
    assert_eq!(next_ws(&mut ws_me).await["data"]["id"], rows[0].0);

    // Starter finishing own task gets no notice; pausing started.done_or_stuck falls back to broad.
    clear_inbox(&h.db).await;
    let t2 = support::action(
        h.addr,
        "edit_task",
        Some("secret"),
        json!({"title":"SelfDone","teamId":"t"}),
    )
    .await
    .1["data"]["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        support::action(
            h.addr,
            "edit_task",
            Some("secret"),
            json!({"id": t2, "state": "done"}),
        )
        .await
        .0,
        200
    );
    assert!(inbox_for(&h.db, "me").await.is_empty());
    expect_no_ws(&mut ws_me).await;

    h.db.read()
        .await
        .execute(
            "UPDATE follows SET paused=true WHERE id='f-me-started'",
            &[],
        )
        .await
        .unwrap();
    let t3 = support::action(
        h.addr,
        "edit_task",
        Some("secret"),
        json!({"title":"PausedPersonal","teamId":"t"}),
    )
    .await
    .1["data"]["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        support::action(
            h.addr,
            "edit_task",
            Some("other-secret"),
            json!({"id": t3, "state": "done"}),
        )
        .await
        .0,
        200
    );
    let rows = inbox_for(&h.db, "me").await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].2.as_deref(), Some("f-me-tc-broad"));
    assert_eq!(next_ws(&mut ws_me).await["data"]["id"], rows[0].0);

    // --- mention.of_me (plain + edit + huddle) and review.raised_for_me (named + unnamed + paused) ---
    let th = support::action(
        h.addr,
        "adjust_thread",
        Some("secret"),
        json!({"host":{"kind":"team","id":"t"},"members":["me","other","third"],"title":"Room"}),
    )
    .await;
    assert_eq!(th.0, 200, "{th:?}");
    let tid = th.1["data"]["thread"]["id"].as_str().unwrap().to_owned();
    h.db.read()
        .await
        .execute(
            "INSERT INTO follows(id,user_id,event,object_id,paused,created_at,updated_at)
             VALUES('f-other-msg-scoped','other','thread.message',$1,false,'2020','2020')",
            &[&tid],
        )
        .await
        .unwrap();

    // Plain message with duplicate @Other mention -> single mention.of_me notice beats broad + scoped.
    clear_inbox(&h.db).await;
    let sent = support::action(
        h.addr,
        "send_message",
        Some("secret"),
        json!({"threadId": tid, "text": "@Other hi @Other"}),
    )
    .await;
    assert_eq!(sent.0, 200, "{sent:?}");
    let mid = sent.1["data"]["message"]["id"].as_str().unwrap().to_owned();
    let rows = inbox_for(&h.db, "other").await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].2.as_deref(), Some("f-other-mention"));
    assert_eq!(next_ws(&mut ws_other).await["data"]["id"], rows[0].0);
    expect_no_ws(&mut ws_other).await;

    // Editing the message (before != null) does NOT re-fire mention.of_me; falls back to broad thread.message.
    clear_inbox(&h.db).await;
    let edited = support::action(
        h.addr,
        "send_message",
        Some("secret"),
        json!({"threadId": tid, "messageId": mid, "text": "@Other edited"}),
    )
    .await;
    assert_eq!(edited.0, 200, "{edited:?}");
    let rows = inbox_for(&h.db, "other").await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].2.as_deref(), Some("f-other-msg-broad"));
    assert_eq!(next_ws(&mut ws_other).await["data"]["id"], rows[0].0);

    // Huddle rings other human members via mention.of_me (beats broad/scoped), never actor.
    clear_inbox(&h.db).await;
    let huddle = support::action(
        h.addr,
        "send_message",
        Some("secret"),
        json!({"threadId": tid, "huddle": {}}),
    )
    .await;
    assert_eq!(huddle.0, 200, "{huddle:?}");
    let rows = inbox_for(&h.db, "other").await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].2.as_deref(), Some("f-other-mention"));
    assert_eq!(next_ws(&mut ws_other).await["data"]["id"], rows[0].0);
    assert!(inbox_for(&h.db, "me").await.is_empty());

    // Named review notifies ONLY the named reviewer (beats broad/scoped), not other members.
    clear_inbox(&h.db).await;
    let rev_named = support::action(
        h.addr,
        "send_message",
        Some("secret"),
        json!({"threadId": tid, "review": {"title": "Named", "reasoning": ["ok"], "reviewer": "other"}}),
    )
    .await;
    assert_eq!(rev_named.0, 200, "{rev_named:?}");
    let other_rows = inbox_for(&h.db, "other").await;
    assert_eq!(other_rows.len(), 1);
    assert_eq!(other_rows[0].2.as_deref(), Some("f-other-rev"));
    assert_eq!(next_ws(&mut ws_other).await["data"]["id"], other_rows[0].0);
    assert!(inbox_for(&h.db, "third").await.is_empty());
    expect_no_ws(&mut ws_third).await;

    // Unnamed review notifies every other human member via review.raised_for_me.
    clear_inbox(&h.db).await;
    let rev_all = support::action(
        h.addr,
        "send_message",
        Some("secret"),
        json!({"threadId": tid, "review": {"title": "All", "reasoning": ["ok"]}}),
    )
    .await;
    assert_eq!(rev_all.0, 200, "{rev_all:?}");
    let other_rows = inbox_for(&h.db, "other").await;
    assert_eq!(other_rows.len(), 1);
    assert_eq!(other_rows[0].2.as_deref(), Some("f-other-rev"));
    assert_eq!(next_ws(&mut ws_other).await["data"]["id"], other_rows[0].0);
    let third_rows = inbox_for(&h.db, "third").await;
    assert_eq!(third_rows.len(), 1);
    assert_eq!(third_rows[0].2.as_deref(), Some("f-third-rev"));
    assert_eq!(next_ws(&mut ws_third).await["data"]["id"], third_rows[0].0);

    // Paused review.raised_for_me on 'other' falls back to broad thread.message; 'third' still gets personal reason.
    clear_inbox(&h.db).await;
    h.db.read()
        .await
        .execute("UPDATE follows SET paused=true WHERE id='f-other-rev'", &[])
        .await
        .unwrap();
    let rev_paused = support::action(
        h.addr,
        "send_message",
        Some("secret"),
        json!({"threadId": tid, "review": {"title": "PausedRev", "reasoning": ["ok"]}}),
    )
    .await;
    assert_eq!(rev_paused.0, 200, "{rev_paused:?}");
    let other_rows = inbox_for(&h.db, "other").await;
    assert_eq!(other_rows.len(), 1);
    assert_eq!(other_rows[0].2.as_deref(), Some("f-other-msg-broad"));
    assert_eq!(next_ws(&mut ws_other).await["data"]["id"], other_rows[0].0);
    let third_rows = inbox_for(&h.db, "third").await;
    assert_eq!(third_rows.len(), 1);
    assert_eq!(third_rows[0].2.as_deref(), Some("f-third-rev"));
    assert_eq!(next_ws(&mut ws_third).await["data"]["id"], third_rows[0].0);
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn reach_rules_for_task_user_document_and_thread() {
    support::migrated(exercise_reach);
}

async fn exercise_reach(url: &str, schema: &str) {
    let h = boot(
        url,
        schema,
        "INSERT INTO users(id,name,kind,role,status,created_at,key_hash,owner_user_id) VALUES
           ('me','Me','human','member','active','2025',encode(sha256('secret'),'hex'),NULL),
           ('other','Other','human','member','active','2025',encode(sha256('other-secret'),'hex'),NULL),
           ('outsider','Outsider','human','member','active','2025',encode(sha256('out-secret'),'hex'),NULL),
           ('factory_u','Factory','human','member','active','2025',encode(sha256('fac-secret'),'hex'),NULL),
           ('noteam_u','NoTeam','human','member','active','2025',encode(sha256('nt-secret'),'hex'),NULL),
           ('owned_ai','OwnedAI','ai','agent','active','2025',encode(sha256('ai-secret'),'hex'),'other');
         INSERT INTO teams(id,name,created_at,is_global) VALUES
           ('t','Team','2025',false),
           ('t_out','OutTeam','2025',false);
         INSERT INTO user_teams(user_id,team_id) VALUES
           ('me','t'),('other','t'),('outsider','t_out');
         INSERT INTO follows(id,user_id,event,object_id,paused,created_at,updated_at)
           SELECT u.id || ':' || e.ev, u.id, e.ev, NULL, false, '2020', '2020'
           FROM users u
           CROSS JOIN (VALUES
             ('task.created'),('task.changed'),
             ('user.created'),('user.changed'),
             ('document.created'),('document.changed')
           ) AS e(ev)
           WHERE u.kind='human';",
    )
    .await;

    let mut ws_other = ws_connect(h.addr, "other-secret", &["user:other"]).await;
    let mut ws_out = ws_connect(h.addr, "out-secret", &["user:outsider"]).await;
    let mut ws_fac = ws_connect(h.addr, "fac-secret", &["user:factory_u"]).await;
    let mut ws_nt = ws_connect(h.addr, "nt-secret", &["user:noteam_u"]).await;

    // 1. Task reach: same team + factory-wide (no teams) reach; disjoint team does not; owner_agent_id reaches.
    let t = support::action(
        h.addr,
        "edit_task",
        Some("secret"),
        json!({"title":"Scoped","teamId":"t"}),
    )
    .await;
    assert_eq!(t.0, 200, "{t:?}");
    let tid = t.1["data"]["task"]["id"].as_str().unwrap().to_owned();
    assert_eq!(inbox_for(&h.db, "other").await.len(), 1);
    assert_eq!(inbox_for(&h.db, "factory_u").await.len(), 1);
    assert_eq!(inbox_for(&h.db, "noteam_u").await.len(), 1);
    assert!(inbox_for(&h.db, "outsider").await.is_empty());
    let _ = next_ws(&mut ws_other).await;
    let _ = next_ws(&mut ws_fac).await;
    let _ = next_ws(&mut ws_nt).await;
    expect_no_ws(&mut ws_out).await;

    // Set owner_agent_id='outsider' directly -> outsider reaches task even across teams.
    clear_inbox(&h.db).await;
    h.db.read()
        .await
        .execute(
            "UPDATE tasks SET owner_agent_id='outsider' WHERE id=$1",
            &[&tid],
        )
        .await
        .unwrap();
    let upd = support::action(
        h.addr,
        "edit_task",
        Some("secret"),
        json!({"id": tid, "title": "OwnedReach"}),
    )
    .await;
    assert_eq!(upd.0, 200, "{upd:?}");
    assert_eq!(inbox_for(&h.db, "outsider").await.len(), 1);
    let _ = next_ws(&mut ws_out).await;
    let _ = next_ws(&mut ws_other).await;
    let _ = next_ws(&mut ws_fac).await;
    let _ = next_ws(&mut ws_nt).await;

    // 2. User reach: team-scoped user reaches same team + factory-wide; no-team user reaches owner/self only (NOT factory-wide).
    clear_inbox(&h.db).await;
    let created_u = support::action(
        h.addr,
        "edit_user",
        Some("secret"),
        json!({"kind":"ai","name":"TeamBot","teams":["Team"]}),
    )
    .await;
    assert_eq!(created_u.0, 200, "{created_u:?}");
    assert_eq!(inbox_for(&h.db, "other").await.len(), 1);
    assert_eq!(inbox_for(&h.db, "factory_u").await.len(), 1);
    assert_eq!(inbox_for(&h.db, "noteam_u").await.len(), 1);
    assert!(inbox_for(&h.db, "outsider").await.is_empty());
    let _ = next_ws(&mut ws_other).await;
    let _ = next_ws(&mut ws_fac).await;
    let _ = next_ws(&mut ws_nt).await;
    expect_no_ws(&mut ws_out).await;

    // Target user with NO teams and owner_user_id='other': ONLY 'other' reaches, NOT factory_u or outsider!
    clear_inbox(&h.db).await;
    let edit_owned = support::action(
        h.addr,
        "edit_user",
        Some("secret"),
        json!({"id":"owned_ai","what":"helper"}),
    )
    .await;
    assert_eq!(edit_owned.0, 200, "{edit_owned:?}");
    assert_eq!(inbox_for(&h.db, "other").await.len(), 1);
    assert!(inbox_for(&h.db, "factory_u").await.is_empty());
    assert!(inbox_for(&h.db, "outsider").await.is_empty());
    let _ = next_ws(&mut ws_other).await;
    expect_no_ws(&mut ws_fac).await;

    // Target human with NO teams edited by 'me': ONLY target itself ('noteam_u') reaches!
    clear_inbox(&h.db).await;
    let edit_nt = support::action(
        h.addr,
        "edit_user",
        Some("secret"),
        json!({"id":"noteam_u","what":"solo"}),
    )
    .await;
    assert_eq!(edit_nt.0, 200, "{edit_nt:?}");
    assert_eq!(inbox_for(&h.db, "noteam_u").await.len(), 1);
    assert!(inbox_for(&h.db, "other").await.is_empty());
    assert!(inbox_for(&h.db, "factory_u").await.is_empty());
    assert!(inbox_for(&h.db, "outsider").await.is_empty());
    let _ = next_ws(&mut ws_nt).await;
    expect_no_ws(&mut ws_fac).await;

    // 3. Document reach: team doc -> everyone; private user ordinary doc -> self/owner only; rule & task artifact -> everyone.
    clear_inbox(&h.db).await;
    let pub_doc = support::action(
        h.addr,
        "edit_document",
        Some("secret"),
        json!({"title":"TeamDoc","body":"hi","scopeKind":"team","scopeId":"t"}),
    )
    .await;
    assert_eq!(pub_doc.0, 200, "{pub_doc:?}");
    let pub_doc_id = pub_doc.1["data"]["document"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(inbox_for(&h.db, "other").await.len(), 1);
    assert_eq!(inbox_for(&h.db, "outsider").await.len(), 1);
    let _ = next_ws(&mut ws_other).await;
    let _ = next_ws(&mut ws_out).await;
    let _ = next_ws(&mut ws_fac).await;
    let _ = next_ws(&mut ws_nt).await;

    // Private ordinary user doc of 'me': nobody else reaches.
    clear_inbox(&h.db).await;
    let priv_doc = support::action(
        h.addr,
        "edit_document",
        Some("secret"),
        json!({"title":"SecretMem","body":"shh","as":"memory"}),
    )
    .await;
    assert_eq!(priv_doc.0, 200, "{priv_doc:?}");
    let priv_doc_id = priv_doc.1["data"]["document"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        h.db.read()
            .await
            .query_one("SELECT count(*) FROM inbox", &[])
            .await
            .unwrap()
            .get::<_, i64>(0),
        0
    );
    expect_no_ws(&mut ws_other).await;

    // Private ordinary user doc of 'owned_ai': owner 'other' reaches, nobody else does.
    clear_inbox(&h.db).await;
    let ai_priv_doc = support::action(
        h.addr,
        "edit_document",
        Some("ai-secret"),
        json!({"title":"AIMem","body":"notes","as":"memory"}),
    )
    .await;
    assert_eq!(ai_priv_doc.0, 200, "{ai_priv_doc:?}");
    let ai_priv_doc_id = ai_priv_doc.1["data"]["document"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(inbox_for(&h.db, "other").await.len(), 1);
    assert!(inbox_for(&h.db, "me").await.is_empty());
    assert!(inbox_for(&h.db, "outsider").await.is_empty());
    assert!(inbox_for(&h.db, "factory_u").await.is_empty());
    let _ = next_ws(&mut ws_other).await;
    expect_no_ws(&mut ws_out).await;

    // Task artifact in user scope -> readable by everyone (outsider reaches).
    clear_inbox(&h.db).await;
    let artifact = support::action(
        h.addr,
        "edit_document",
        Some("secret"),
        json!({"title":"Art","body":"out","scopeKind":"user","scopeId":"me","parent":{"kind":"task","id":tid}}),
    )
    .await;
    assert_eq!(artifact.0, 200, "{artifact:?}");
    assert_eq!(inbox_for(&h.db, "outsider").await.len(), 1);
    let _ = next_ws(&mut ws_out).await;
    let _ = next_ws(&mut ws_other).await;
    let _ = next_ws(&mut ws_fac).await;
    let _ = next_ws(&mut ws_nt).await;

    // 4. Thread reach: team -> non-member reaches; DM -> member only; document host -> follows doc visibility; deleted -> none.
    h.db.read()
        .await
        .batch_execute(
            "INSERT INTO follows(id,user_id,event,object_id,paused,created_at,updated_at)
             SELECT u.id || ':' || e.ev, u.id, e.ev, NULL, false, '2020', '2020'
             FROM users u
             CROSS JOIN (VALUES ('thread.created'),('thread.changed'),('thread.message')) AS e(ev)
             WHERE u.kind='human';",
        )
        .await
        .unwrap();
    clear_inbox(&h.db).await;
    let dm = support::action(
        h.addr,
        "adjust_thread",
        Some("secret"),
        json!({"host":{"kind":"user","id":"me"},"members":["me","other"],"title":"DM"}),
    )
    .await;
    assert_eq!(dm.0, 200, "{dm:?}");
    let dm_id = dm.1["data"]["thread"]["id"].as_str().unwrap().to_owned();
    assert_eq!(inbox_for(&h.db, "other").await.len(), 1);
    assert!(inbox_for(&h.db, "outsider").await.is_empty());
    assert!(inbox_for(&h.db, "factory_u").await.is_empty());
    let _ = next_ws(&mut ws_other).await;
    expect_no_ws(&mut ws_out).await;

    // Team thread -> non-member 'outsider' reaches!
    clear_inbox(&h.db).await;
    let team_th = support::action(
        h.addr,
        "adjust_thread",
        Some("secret"),
        json!({"host":{"kind":"team","id":"t"},"members":["me"],"title":"TeamRoom"}),
    )
    .await;
    assert_eq!(team_th.0, 200, "{team_th:?}");
    let team_th_id = team_th.1["data"]["thread"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(inbox_for(&h.db, "outsider").await.len(), 1);
    let _ = next_ws(&mut ws_out).await;
    let _ = next_ws(&mut ws_other).await;
    let _ = next_ws(&mut ws_fac).await;
    let _ = next_ws(&mut ws_nt).await;

    // Private document thread: even with 'other' in participants, 'other' cannot reach!
    clear_inbox(&h.db).await;
    let priv_th = support::action(
        h.addr,
        "adjust_thread",
        Some("secret"),
        json!({"host":{"kind":"document","id":priv_doc_id},"members":["me","other"],"title":"PrivDocTh"}),
    )
    .await;
    assert_eq!(priv_th.0, 200, "{priv_th:?}");
    assert_eq!(
        h.db.read()
            .await
            .query_one("SELECT count(*) FROM inbox", &[])
            .await
            .unwrap()
            .get::<_, i64>(0),
        0
    );
    expect_no_ws(&mut ws_other).await;

    // Owned-AI private document thread: owner 'other' reaches even when NOT in participants; outsider does not!
    clear_inbox(&h.db).await;
    let ai_doc_th = support::action(
        h.addr,
        "adjust_thread",
        Some("ai-secret"),
        json!({"host":{"kind":"document","id":ai_priv_doc_id},"members":["owned_ai"],"title":"AIDocTh"}),
    )
    .await;
    assert_eq!(ai_doc_th.0, 200, "{ai_doc_th:?}");
    assert_eq!(inbox_for(&h.db, "other").await.len(), 1);
    assert!(inbox_for(&h.db, "outsider").await.is_empty());
    assert!(inbox_for(&h.db, "factory_u").await.is_empty());
    let _ = next_ws(&mut ws_other).await;
    expect_no_ws(&mut ws_out).await;

    // Public document thread: non-member 'outsider' reaches!
    clear_inbox(&h.db).await;
    let pub_doc_th = support::action(
        h.addr,
        "adjust_thread",
        Some("secret"),
        json!({"host":{"kind":"document","id":pub_doc_id},"members":["me"],"title":"PubDocTh"}),
    )
    .await;
    assert_eq!(pub_doc_th.0, 200, "{pub_doc_th:?}");
    assert_eq!(inbox_for(&h.db, "outsider").await.len(), 1);
    let _ = next_ws(&mut ws_out).await;
    let _ = next_ws(&mut ws_other).await;
    let _ = next_ws(&mut ws_fac).await;
    let _ = next_ws(&mut ws_nt).await;

    // Deleting a thread produces NO notices (deleted_at IS NOT NULL).
    clear_inbox(&h.db).await;
    let del_dm = support::action(
        h.addr,
        "adjust_thread",
        Some("secret"),
        json!({"id": dm_id, "deleted": true}),
    )
    .await;
    assert_eq!(del_dm.0, 200, "{del_dm:?}");
    let del_team = support::action(
        h.addr,
        "adjust_thread",
        Some("secret"),
        json!({"id": team_th_id, "deleted": true}),
    )
    .await;
    assert_eq!(del_team.0, 200, "{del_team:?}");
    assert_eq!(
        h.db.read()
            .await
            .query_one("SELECT count(*) FROM inbox", &[])
            .await
            .unwrap()
            .get::<_, i64>(0),
        0
    );
    expect_no_ws(&mut ws_other).await;
    expect_no_ws(&mut ws_out).await;
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn corrupt_participants_do_not_grant_reach_or_personal_notices() {
    support::migrated(exercise_corrupt_participants);
}

async fn exercise_corrupt_participants(url: &str, schema: &str) {
    let h = boot(
        url,
        schema,
        "INSERT INTO users(id,name,kind,role,status,created_at,key_hash) VALUES
           ('me','Me','human','member','active','2025',encode(sha256('secret'),'hex')),
           ('other','Other','human','member','active','2025',encode(sha256('other-secret'),'hex')),
           ('system:propagation','HyperIdle','ai','system','active','2025',encode(sha256('prop-secret'),'hex'));
         INSERT INTO teams(id,name,created_at,is_global) VALUES ('t','Team','2025',false);
         INSERT INTO user_teams(user_id,team_id) VALUES ('me','t'),('other','t');
         INSERT INTO threads(id,host_kind,host_id,initiator_id,participants,pinned,position,last_active_at,created_at) VALUES
           ('dm-corrupt','user','me','me','[\"me\",\"other\",\"\"]',false,0,'2025','2025'),
           ('team-corrupt','team','t','me','[\"me\",\"other\",\"\"]',false,0,'2025','2025');
         INSERT INTO follows(id,user_id,event,object_id,paused,created_at,updated_at) VALUES
           ('f-dm','other','thread.message',NULL,false,'2020','2020'),
           ('f-rev','other','review.raised_for_me',NULL,false,'2020','2020');",
    )
    .await;
    let mut ws = ws_connect(h.addr, "other-secret", &["user:other"]).await;

    // 1. DM with corrupt empty-string participant must not grant reach to 'other'.
    let res = support::action(
        h.addr,
        "send_message",
        Some("prop-secret"),
        json!({"threadId":"dm-corrupt","text":"Hello"}),
    )
    .await;
    assert_eq!(res.0, 200, "{res:?}");
    assert!(
        inbox_for(&h.db, "other").await.is_empty(),
        "corrupt DM participants leaked a notice"
    );
    expect_no_ws(&mut ws).await;

    // 2. Team thread with corrupt participants: unnamed review must not fire review.raised_for_me
    //    (broad thread.message still fires since team threads are readable without membership).
    let res = support::action(
        h.addr,
        "send_message",
        Some("prop-secret"),
        json!({"threadId":"team-corrupt","review":{"title":"Check","reasoning":["ok"]}}),
    )
    .await;
    assert_eq!(res.0, 200, "{res:?}");
    let rows = inbox_for(&h.db, "other").await;
    assert_eq!(rows.len(), 1);
    assert_eq!(
        rows[0].2.as_deref(),
        Some("f-dm"),
        "corrupt participants must not trigger review.raised_for_me"
    );
    assert_eq!(next_ws(&mut ws).await["data"]["id"], rows[0].0);
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn woke_asker_is_skipped_by_event_follows_while_other_followers_still_hear() {
    support::migrated(async |url, schema| {
        let h = boot(
            url,
            schema,
            "INSERT INTO users(id,name,kind,role,status,created_at,key_hash) VALUES
               ('asker','Asker','human','member','active','2025',encode(sha256('asker-secret'),'hex')),
               ('responder','Responder','human','member','active','2025',encode(sha256('resp-secret'),'hex')),
               ('watcher','Watcher','human','member','active','2025',encode(sha256('watch-secret'),'hex'));
             INSERT INTO teams(id,name,created_at,is_global) VALUES ('t','Team','2025',false);
             INSERT INTO user_teams(user_id,team_id) VALUES ('asker','t'),('responder','t'),('watcher','t');
             INSERT INTO threads(id,host_kind,host_id,initiator_id,participants,pinned,position,last_active_at,created_at) VALUES
               ('room','team','t','asker','[\"asker\",\"responder\",\"watcher\"]',false,0,'2025','2025');
             INSERT INTO follows(id,user_id,event,object_id,paused,created_at,updated_at) VALUES
               ('f-asker-msg','asker','thread.message',NULL,false,'2020-01-01','2020-01-01'),
               ('f-asker-chg','asker','thread.changed',NULL,false,'2020-01-01','2020-01-01'),
               ('f-watch-msg','watcher','thread.message',NULL,false,'2020-01-01','2020-01-01'),
               ('f-watch-chg','watcher','thread.changed',NULL,false,'2020-01-01','2020-01-01');",
        )
        .await;
        let mut ws_asker = ws_connect(h.addr, "asker-secret", &["user:asker"]).await;
        let mut ws_watch = ws_connect(h.addr, "watch-secret", &["user:watcher"]).await;

        let (st, q) = support::action(
            h.addr,
            "send_message",
            Some("asker-secret"),
            json!({"threadId":"room","questionnaire":{"title":"Pick","question":"Which?","options":["A","B"]}}),
        )
        .await;
        assert_eq!(st, 200, "{q}");
        let q_id = q["data"]["message"]["id"].as_str().unwrap().to_owned();
        let _ = next_ws(&mut ws_watch).await;
        clear_inbox(&h.db).await;

        // Answering resolves the question and the conversation: asker is skipped on both
        // thread.message and thread.changed, while watcher receives both.
        let (st, ans) = support::action(
            h.addr,
            "send_message",
            Some("resp-secret"),
            json!({"threadId":"room","answer":{"resolvesMessageId":q_id,"option":"A"}}),
        )
        .await;
        assert_eq!(st, 200, "{ans}");
        assert!(inbox_for(&h.db, "asker").await.is_empty());
        expect_no_ws(&mut ws_asker).await;
        let watched = inbox_for(&h.db, "watcher").await;
        assert_eq!(watched.len(), 2, "{watched:?}");
        let _ = next_ws(&mut ws_watch).await;
        let _ = next_ws(&mut ws_watch).await;
    });
}
