#[path = "support/sockets.rs"]
mod sockets;
use sockets::*;
mod support;
use serde_json::{Value, json};
use tokio::net::TcpListener;

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn adjust_thread() {
    support::migrated(exercise);
}

async fn connect(url: &str, schema: &str) -> tokio_postgres::Client {
    let (db, conn) = url
        .parse::<tokio_postgres::Config>()
        .unwrap()
        .dbname(schema)
        .connect(tokio_postgres::NoTls)
        .await
        .unwrap();
    tokio::spawn(conn);
    db
}

async fn wait_for_lock_waiters(db: &tokio_postgres::Client, schema: &str, expected: i64) {
    for _ in 0..100 {
        let waiting: i64 = db
            .query_one(
                "SELECT count(*) FROM pg_stat_activity WHERE datname=$1 AND wait_event_type='Lock'",
                &[&schema],
            )
            .await
            .unwrap()
            .get(0);
        if waiting >= expected {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("timed out waiting for {expected} PostgreSQL lock waiter(s)");
}

async fn exercise(url: &str, schema: &str) {
    let db = connect(url, schema).await;
    db.batch_execute(
        "SET search_path=public;
         INSERT INTO users(id,name,kind,role,status,created_at,key_hash,owner_user_id,discipline) VALUES
           ('me','Me','human','member','active','2025',encode(sha256('secret'),'hex'),NULL,'eng'),
           ('other','Other','human','member','active','2025',encode(sha256('other-secret'),'hex'),NULL,NULL),
           ('outsider','Outsider','human','member','active','2025',encode(sha256('outsider-secret'),'hex'),NULL,NULL),
           ('bot','Bot','ai','agent','active','2025',encode(sha256('bot-secret'),'hex'),'me','qa'),
           ('sys','System','ai','system','active','2025',NULL,NULL,NULL),
           ('system:propagation','HyperIdle','ai','system','active','2025',encode(sha256('sys-secret'),'hex'),NULL,NULL);
         INSERT INTO teams(id,name,created_at,is_global) VALUES
           ('t','Team','2025',false),
           ('t_out','OutTeam','2025',false);
         INSERT INTO user_teams(user_id,team_id) VALUES
           ('me','t'),
           ('other','t'),
           ('outsider','t_out');
         INSERT INTO documents(id,scope_kind,scope_id,title,body,format,status,slot,parent_kind,parent_id,updated_by,created_at,updated_at) VALUES
           ('doc_priv_other','user','other','Other Private','','markdown','active','ordinary',NULL,NULL,'other','2025','2025'),
           ('doc_priv_bot','user','bot','Bot Memory','','markdown','active','ordinary',NULL,NULL,'bot','2025','2025'),
           ('doc_artifact','user','other','Task Artifact','','markdown','active','ordinary','task','task1','other','2025','2025'),
           ('doc_rule','user','other','Shared Rule','','markdown','active','rule',NULL,NULL,'other','2025','2025'),
           ('doc_shared','factory',NULL,'Shared Doc','','markdown','active','ordinary',NULL,NULL,'me','2025','2025'),
           ('doc_race_edit','factory',NULL,'Race Edit Doc','','markdown','active','ordinary',NULL,NULL,'me','2025','2025'),
           ('doc_race_create','factory',NULL,'Race Create Doc','','markdown','active','ordinary',NULL,NULL,'me','2025','2025');",
    )
    .await
    .unwrap();
    let db = std::sync::Arc::new(tokio::sync::RwLock::new(db));
    let app = hyperidle_server::router(hyperidle_server::Inbox::new(db.clone()), "deployment", "1")
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let call =
        async |input: Value| support::action(addr, "adjust_thread", Some("secret"), input).await;
    let call_as = async |key: &str, input: Value| {
        support::action(addr, "adjust_thread", Some(key), input).await
    };
    let count = async || {
        db.read()
            .await
            .query_one("SELECT count(*) FROM changes WHERE object='thread'", &[])
            .await
            .unwrap()
            .get::<_, i64>(0)
    };

    // Auth: missing key => 401; deployment key => 403 no_person.
    assert_eq!(
        support::action(addr, "adjust_thread", None, json!({}))
            .await
            .0,
        401
    );
    let (st, no_person) = call_as("deployment", json!({})).await;
    assert_eq!(st, 403);
    assert_eq!(no_person["problems"][0]["code"], "no_person");

    // Global socket connected before create to verify thread.created never leaks title.
    let mut global = ws_connect(addr, "outsider-secret", &["conversations"]).await;

    // Schema & title limits (Zod 4 counts Unicode code points: 512 ok, 513 rejected).
    let (st, over_title) = call(json!({"title":"🚲".repeat(513)})).await;
    assert_eq!(st, 400);
    assert_eq!(
        over_title["details"]["issues"],
        json!([{
            "origin":"string","code":"too_big","maximum":512,"inclusive":true,
            "path":["title"],"message":"Too big: expected string to have <=512 characters"
        }])
    );
    assert_eq!(call(json!({"members":[]})).await.0, 400);
    assert_eq!(call(json!({"members":[""]})).await.0, 400);
    assert_eq!(call(json!({"position":-1})).await.0, 400);
    assert_eq!(call(json!({"position":2147483648i64})).await.0, 400);
    assert_eq!(call(json!({"position":1.5})).await.0, 400);
    assert_eq!(call(json!({"extra":true})).await.0, 400);
    assert_eq!(
        call(json!({"id":"t","message":{"id":"m","extra":true}}))
            .await
            .0,
        400
    );

    // Pure invariants return 422 before acquiring the DB write lock (matches TS adjustThreadRun).
    {
        let _read_guard = db.read().await;
        let (st, empty_err) =
            tokio::time::timeout(std::time::Duration::from_secs(2), call(json!({"id":"t"})))
                .await
                .expect("pure invariant refusal should not wait for DB write lock");
        assert_eq!(st, 422);
        assert_eq!(empty_err["problems"][0]["code"], "adjust_empty");
    }
    assert_eq!(
        call(json!({"id":"t","host":{"kind":"team","id":"t"}}))
            .await
            .1["problems"][0]["code"],
        "adjust_host_on_existing"
    );
    let (st, combined) = call(json!({"message":{"id":"m"}})).await;
    assert_eq!(st, 422);
    assert_eq!(
        combined["problems"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["code"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec!["adjust_message_needs_thread", "adjust_message_empty"]
    );
    assert_eq!(
        call(json!({"id":"t","message":{"id":"m"}})).await.1["problems"][0]["code"],
        "adjust_message_empty"
    );
    assert_eq!(count().await, 0);
    expect_no_ws(&mut global).await;

    // Empty create defaults + 512-emoji title + ThreadView shape.
    let (st, empty) = call(json!({})).await;
    assert_eq!(st, 200, "{empty}");
    assert_eq!(empty["data"]["thread"]["hostKind"], "user");
    assert_eq!(empty["data"]["thread"]["hostId"], "me");
    assert_eq!(empty["data"]["thread"]["members"], json!(["me"]));
    assert_eq!(empty["data"]["thread"]["pinned"], false);
    assert_eq!(empty["data"]["thread"]["position"], 0);
    assert_eq!(empty["data"]["thread"]["title"], Value::Null);
    assert_eq!(empty["data"]["hostTitle"], Value::Null);
    assert_eq!(empty["data"]["headMessageId"], Value::Null);
    assert_eq!(empty["data"]["messages"], json!([]));
    assert_eq!(
        empty["data"]["members"],
        json!([{"id":"me","name":"Me","discipline":"eng","isAgent":false}])
    );
    let created_empty = next_ws(&mut global).await;
    assert_eq!(created_empty["kind"], "thread.created");
    assert!(created_empty["data"]["before"].is_null());
    assert!(created_empty["data"]["after"].get("title").is_none());

    let max_title = "🚲".repeat(512);
    let (st, max_res) = call(json!({
        "title": max_title,
        "position": 2147483647,
        "host": {"kind": "user", "id": "me", "extra": "ignored"}
    }))
    .await;
    assert_eq!(st, 200, "{max_res}");
    assert_eq!(max_res["data"]["thread"]["title"], max_title);
    assert_eq!(max_res["data"]["thread"]["position"], 2147483647);
    let max_evt = next_ws(&mut global).await;
    assert_eq!(max_evt["kind"], "thread.created");
    assert!(max_evt["data"]["after"].get("title").is_none());

    // Create private DM with deduped members and verify audit row + global socket title redaction.
    let (st, v) =
        call(json!({"members":["other","me","other"],"title":"Private","pinned":true})).await;
    assert_eq!(st, 200, "{v}");
    let view = &v["data"];
    assert_eq!(view["thread"]["members"], json!(["me", "other"]));
    assert_eq!(view["thread"]["computedTitle"], "Private");
    let id = view["thread"]["id"].as_str().unwrap().to_owned();
    let created_ws = next_ws(&mut global).await;
    assert_eq!(created_ws["kind"], "thread.created");
    assert_eq!(created_ws["data"]["objectId"], id);
    assert!(created_ws["data"]["after"].get("title").is_none());
    let audit_row = db
        .read()
        .await
        .query_one(
            r#"SELECT kind,actor,"before","after" FROM changes WHERE object='thread' AND object_id=$1"#,
            &[&id],
        )
        .await
        .unwrap();
    assert_eq!(audit_row.get::<_, &str>(0), "created");
    assert_eq!(audit_row.get::<_, &str>(1), "me");
    assert!(audit_row.get::<_, Option<&str>>(2).is_none());
    let audit_after: Value = serde_json::from_str(audit_row.get(3)).unwrap();
    assert_eq!(audit_after["title"], "Private");
    assert_eq!(audit_after["members"], json!(["me", "other"]));

    // Non-member on DM is refused with not_a_member.
    assert_eq!(
        call_as("outsider-secret", json!({"id":id,"title":"x"}))
            .await
            .1["problems"][0]["code"],
        "not_a_member"
    );

    // No-op writes emit 0 audit rows and 0 WS events.
    let before_noops = count().await;
    for noop in [
        json!({"id":id,"pinned":true}),
        json!({"id":id,"title":"Private"}),
        json!({"id":id,"position":0.0}),
        json!({"id":id,"members":["other","me","other"]}),
        json!({"id":id,"resolved":false}),
        json!({"id":id,"deleted":false}),
    ] {
        assert_eq!(call(noop.clone()).await.0, 200, "{noop}");
    }
    assert_eq!(count().await, before_noops);
    expect_no_ws(&mut global).await;

    // Seed messages (plain comment, proposed change, redacted, active review for headMessageId, huddle).
    db.read()
        .await
        .batch_execute(&format!(
            "INSERT INTO messages(id,thread_id,type,sender_id,payload,client_key,created_at,redacted_at) VALUES
              ('comment','{id}','plain','other','{{\"text\":\"hi\"}}','c1','2025-01-01T00:00:01Z',NULL),
              ('proposal','{id}','plain','other','{{\"text\":\"fix\",\"change\":{{\"from\":\"old\",\"to\":\"new\"}}}}','c2','2025-01-01T00:00:02Z',NULL),
              ('redacted','{id}','plain','other','{{\"text\":\"secret\"}}','c3','2025-01-01T00:00:03Z','2025-01-01T00:00:04Z'),
              ('ask','{id}','questionnaire','other','{{\"title\":\"Pick?\"}}','c4','2025-01-01T00:00:05Z',NULL);"
        ))
        .await
        .unwrap();

    let mut member = ws_connect(addr, "other-secret", &[&format!("thread:{id}")]).await;

    // Failed message edit alongside thread field change leaves everything untouched.
    let (st, bad_msg) = call(json!({
        "id": id,
        "title": "ShouldNotSave",
        "message": {"id": "missing-msg", "resolved": true}
    }))
    .await;
    assert_eq!(st, 422);
    assert_eq!(bad_msg["problems"][0]["code"], "not_found");
    assert_eq!(
        call(json!({"id":id,"message":{"id":"redacted","resolved":true}}))
            .await
            .1["problems"][0]["code"],
        "message_changed"
    );
    assert_eq!(count().await, before_noops);
    expect_no_ws(&mut member).await;
    expect_no_ws(&mut global).await;

    // Failed DB write rolls back both thread and message changes with no WS events.
    let update =
        json!({"id":id,"title":"Edited","position":2.0,"message":{"id":"comment","resolved":true}});
    db.read()
        .await
        .batch_execute("ALTER TABLE changes ADD CONSTRAINT fail_change CHECK(kind<>'changed')")
        .await
        .unwrap();
    assert_eq!(call(update.clone()).await.0, 500);
    db.read()
        .await
        .batch_execute("ALTER TABLE changes DROP CONSTRAINT fail_change")
        .await
        .unwrap();
    let unchanged = call(json!({"id":id,"pinned":true})).await.1;
    assert_eq!(unchanged["data"]["thread"]["title"], "Private");
    assert_eq!(unchanged["data"]["headMessageId"], "ask");
    assert_eq!(
        unchanged["data"]["messages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec!["ask", "redacted", "proposal", "comment"]
    );
    assert_eq!(
        unchanged["data"]["messages"][1]["payload"],
        json!({"text":"secret"})
    );
    assert!(unchanged["data"]["messages"][3]["resolvedAt"].is_null());
    expect_no_ws(&mut member).await;
    expect_no_ws(&mut global).await;

    // Successful edit updates thread + message, writes audit, and strips title only on global socket.
    let (st, v) = call(update).await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["data"]["thread"]["position"], 2);
    assert!(v["data"]["messages"][3]["resolvedAt"].is_string());
    assert_eq!(count().await, before_noops + 1);
    let event = next_ws(&mut member).await;
    assert_eq!(event["data"]["before"]["title"], "Private");
    assert_eq!(event["data"]["after"]["title"], "Edited");
    let summary = next_ws(&mut global).await;
    assert_eq!(summary["kind"], "thread.changed");
    assert_eq!(summary["data"]["id"], event["data"]["id"]);
    for side in ["before", "after"] {
        assert!(summary["data"][side].get("title").is_none());
    }

    // Float position matching current int (2.0 == 2) is a no-op.
    assert_eq!(call(json!({"id":id,"position":2.0})).await.0, 200);
    assert_eq!(count().await, before_noops + 1);
    expect_no_ws(&mut member).await;
    expect_no_ws(&mut global).await;

    // Message-only edits: reopen comment + settle proposed change (and refuse second settle).
    let (st, reopened) = call(json!({"id":id,"message":{"id":"comment","resolved":false}})).await;
    assert_eq!(st, 200, "{reopened}");
    assert!(reopened["data"]["messages"][3]["resolvedAt"].is_null());
    let msg_evt = next_ws(&mut member).await;
    assert_eq!(msg_evt["data"]["before"], json!({"id": id}));
    assert_eq!(
        msg_evt["data"]["after"]["message"],
        json!({"messageId": "comment", "resolvedAt": null})
    );
    let _ = next_ws(&mut global).await;

    let (st, applied) = call(json!({"id":id,"message":{"id":"proposal","change":"applied"}})).await;
    assert_eq!(st, 200, "{applied}");
    assert_eq!(
        applied["data"]["messages"][2]["payload"]["change"]["settled"]["state"],
        "applied"
    );
    let _ = next_ws(&mut member).await;
    let _ = next_ws(&mut global).await;
    assert_eq!(
        call(json!({"id":id,"message":{"id":"proposal","change":"dismissed"}}))
            .await
            .1["problems"][0]["code"],
        "change_settled"
    );

    // Clear title to null => restores computedTitle fallback; repeated title:null is no-op; "" falls back.
    let (st, cleared) = call(json!({"id":id,"title":null})).await;
    assert_eq!(st, 200, "{cleared}");
    assert!(cleared["data"]["thread"]["title"].is_null());
    assert_eq!(cleared["data"]["thread"]["computedTitle"], "Other");
    let _ = next_ws(&mut member).await;
    let clear_global = next_ws(&mut global).await;
    for side in ["before", "after"] {
        assert!(clear_global["data"][side].get("title").is_none());
    }
    let before_null_noop = count().await;
    assert_eq!(call(json!({"id":id,"title":null})).await.0, 200);
    assert_eq!(count().await, before_null_noop);
    expect_no_ws(&mut member).await;
    expect_no_ws(&mut global).await;

    let (st, blank_title) = call(json!({"id":id,"title":""})).await;
    assert_eq!(st, 200, "{blank_title}");
    assert_eq!(blank_title["data"]["thread"]["title"], "");
    assert_eq!(blank_title["data"]["thread"]["computedTitle"], "Other");
    let _ = next_ws(&mut member).await;
    let _ = next_ws(&mut global).await;

    // Resolved toggle: true -> false -> false (no-op).
    let (st, res_t) = call(json!({"id":id,"resolved":true})).await;
    assert_eq!(st, 200, "{res_t}");
    assert!(res_t["data"]["thread"]["resolvedAt"].is_string());
    let _ = next_ws(&mut member).await;
    let _ = next_ws(&mut global).await;
    let (st, res_f) = call(json!({"id":id,"resolved":false})).await;
    assert_eq!(st, 200, "{res_f}");
    assert!(res_f["data"]["thread"]["resolvedAt"].is_null());
    let _ = next_ws(&mut member).await;
    let _ = next_ws(&mut global).await;

    // Removing a subscribed member while changing title sends content-free update on thread:<id> (no leak).
    let (st, kick) = call(json!({"id":id,"members":["me"],"title":"SecretAfterKick"})).await;
    assert_eq!(st, 200, "{kick}");
    assert_eq!(
        next_ws(&mut member).await,
        json!({"type":"update","topic":format!("thread:{id}")})
    );
    expect_no_ws(&mut member).await;
    let kick_global = next_ws(&mut global).await;
    for side in ["before", "after"] {
        assert!(kick_global["data"][side].get("title").is_none());
    }

    // Re-add other, subscribe, then delete with title change => content-free update, hidden from open/search.
    assert_eq!(call(json!({"id":id,"members":["me","other"]})).await.0, 200);
    let _ = next_ws(&mut global).await;
    let mut member = ws_connect(addr, "other-secret", &[&format!("thread:{id}")]).await;

    let (st, del) = call(json!({"id":id,"deleted":true,"title":"SecretBeforeDelete"})).await;
    assert_eq!(st, 200, "{del}");
    assert!(del["data"]["thread"]["deletedAt"].is_string());
    assert_eq!(
        next_ws(&mut member).await,
        json!({"type":"update","topic":format!("thread:{id}")})
    );
    expect_no_ws(&mut member).await;
    let del_global = next_ws(&mut global).await;
    for side in ["before", "after"] {
        assert!(del_global["data"][side].get("title").is_none());
    }
    assert_eq!(
        support::action(addr, "open_thread", Some("secret"), json!({"id":id}))
            .await
            .1["problems"][0]["code"],
        "not_found"
    );
    assert_eq!(
        support::action(addr, "search_threads", Some("secret"), json!({"ids":[id]}))
            .await
            .1["data"],
        json!([])
    );
    assert_eq!(
        call(json!({"id":id,"members":["me"]})).await.1["problems"][0]["code"],
        "thread_deleted"
    );
    assert_eq!(
        call(json!({"id":id,"deleted":true})).await.1["problems"][0]["code"],
        "thread_deleted"
    );

    // Restore makes thread openable again; second deleted:false is no-op.
    let (st, restored) = call(json!({"id":id,"deleted":false,"members":["me","other"]})).await;
    assert_eq!(st, 200, "{restored}");
    assert!(restored["data"]["thread"]["deletedAt"].is_null());
    assert_eq!(
        support::action(addr, "open_thread", Some("secret"), json!({"id":id}))
            .await
            .0,
        200
    );
    let _ = next_ws(&mut global).await;

    // Self-removal on DM returns resulting ThreadView, then blocks future adjust/open.
    let (st, left_dm) = call(json!({"id":id,"members":["other"]})).await;
    assert_eq!(st, 200, "{left_dm}");
    assert_eq!(left_dm["data"]["thread"]["members"], json!(["other"]));
    let _ = next_ws(&mut global).await;
    assert_eq!(
        call(json!({"id":id,"pinned":false})).await.1["problems"][0]["code"],
        "not_a_member"
    );
    assert_eq!(
        support::action(addr, "open_thread", Some("secret"), json!({"id":id}))
            .await
            .1["problems"][0]["code"],
        "not_found"
    );

    // Non-members may adjust shared team and factory threads.
    for (kind, host_id) in [("team", "t"), ("factory", "factory")] {
        let (st, shared) = call(json!({"host":{"kind":kind,"id":host_id}})).await;
        assert_eq!(st, 200, "{shared}");
        let shared_id = shared["data"]["thread"]["id"].as_str().unwrap();
        let (st, edited) = call_as("outsider-secret", json!({"id":shared_id,"pinned":true})).await;
        assert_eq!(st, 200, "{edited}");
        assert_eq!(edited["data"]["thread"]["pinned"], true);
        let _ = next_ws(&mut global).await;
        let _ = next_ws(&mut global).await;
    }

    // Document host access: missing, private other-user, owned-agent, artifact, rule, system:propagation.
    assert_eq!(
        call(json!({"host":{"kind":"document","id":"missing"}}))
            .await
            .1["problems"][0]["code"],
        "not_found"
    );
    assert_eq!(
        call(json!({"host":{"kind":"document","id":"doc_priv_other"}}))
            .await
            .1["problems"][0]["code"],
        "not_found"
    );
    let (st, bot_doc_thr) = call(json!({"host":{"kind":"document","id":"doc_priv_bot"}})).await;
    assert_eq!(st, 200, "{bot_doc_thr}");
    assert_eq!(bot_doc_thr["data"]["hostTitle"], "Bot Memory");
    assert_eq!(bot_doc_thr["data"]["thread"]["computedTitle"], "Bot Memory");
    let bot_doc_tid = bot_doc_thr["data"]["thread"]["id"].as_str().unwrap();
    expect_no_ws(&mut global).await;
    // Even if outsider is added to participants on a private document thread, outsider still gets not_found.
    assert_eq!(
        call(json!({"id":bot_doc_tid,"members":["me","outsider"]}))
            .await
            .0,
        200
    );
    expect_no_ws(&mut global).await;
    assert_eq!(
        call_as("outsider-secret", json!({"id":bot_doc_tid,"pinned":true}))
            .await
            .1["problems"][0]["code"],
        "not_found"
    );
    // Stranger trying to restore a deleted private-doc thread gets not_found, not thread_deleted.
    assert_eq!(call(json!({"id":bot_doc_tid,"deleted":true})).await.0, 200);
    expect_no_ws(&mut global).await;
    assert_eq!(
        call_as("outsider-secret", json!({"id":bot_doc_tid,"deleted":false}))
            .await
            .1["problems"][0]["code"],
        "not_found"
    );
    assert_eq!(
        call_as(
            "outsider-secret",
            json!({"host":{"kind":"document","id":"doc_priv_bot"}})
        )
        .await
        .1["problems"][0]["code"],
        "not_found"
    );
    // Artifact and rule docs are readable even in another user's private scope.
    for doc_id in ["doc_artifact", "doc_rule"] {
        let (st, res) = call(json!({"host":{"kind":"document","id":doc_id}})).await;
        assert_eq!(st, 200, "{doc_id}: {res}");
        let _ = next_ws(&mut global).await;
    }
    // Readable shared document thread allows non-members, but refuses system:propagation.
    let (st, shared_doc_thr) = call(json!({"host":{"kind":"document","id":"doc_shared"}})).await;
    assert_eq!(st, 200, "{shared_doc_thr}");
    let shared_doc_tid = shared_doc_thr["data"]["thread"]["id"].as_str().unwrap();
    let _ = next_ws(&mut global).await;
    assert_eq!(
        call_as(
            "outsider-secret",
            json!({"id":shared_doc_tid,"pinned":true})
        )
        .await
        .0,
        200
    );
    let _ = next_ws(&mut global).await;
    assert_eq!(
        call_as(
            "sys-secret",
            json!({"host":{"kind":"document","id":"doc_shared"}})
        )
        .await
        .1["problems"][0]["code"],
        "not_found"
    );
    assert_eq!(
        call_as("sys-secret", json!({"id":shared_doc_tid,"pinned":false}))
            .await
            .1["problems"][0]["code"],
        "not_found"
    );

    // Concurrent document FOR SHARE lock: narrowing doc_race_edit/doc_race_create to private blocks
    // outsider's adjust_thread until commit, then EPQ re-evaluates VISIBLE and refuses with not_found.
    let (st, race_doc_thr) = call(json!({"host":{"kind":"document","id":"doc_race_edit"}})).await;
    assert_eq!(st, 200, "{race_doc_thr}");
    let race_doc_tid = race_doc_thr["data"]["thread"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let _ = next_ws(&mut global).await;

    let mut locker = connect(url, schema).await;
    let observer = connect(url, schema).await;
    {
        let before_race = count().await;
        let tx = locker.transaction().await.unwrap();
        tx.execute(
            "UPDATE documents SET scope_kind='user', scope_id='me' WHERE id='doc_race_edit'",
            &[],
        )
        .await
        .unwrap();
        let tid = race_doc_tid.clone();
        let req = tokio::spawn(async move {
            support::action(
                addr,
                "adjust_thread",
                Some("outsider-secret"),
                json!({"id": tid, "title": "SnuckIn"}),
            )
            .await
        });
        wait_for_lock_waiters(&observer, schema, 1).await;
        tx.commit().await.unwrap();
        let (st, body) = req.await.unwrap();
        assert_eq!(st, 422, "{body}");
        assert_eq!(body["problems"][0]["code"], "not_found");
        assert_eq!(count().await, before_race);
    }
    {
        let before_race = count().await;
        let tx = locker.transaction().await.unwrap();
        tx.execute(
            "UPDATE documents SET scope_kind='user', scope_id='me' WHERE id='doc_race_create'",
            &[],
        )
        .await
        .unwrap();
        let req = tokio::spawn(async move {
            support::action(
                addr,
                "adjust_thread",
                Some("outsider-secret"),
                json!({"host": {"kind": "document", "id": "doc_race_create"}}),
            )
            .await
        });
        wait_for_lock_waiters(&observer, schema, 1).await;
        tx.commit().await.unwrap();
        let (st, body) = req.await.unwrap();
        assert_eq!(st, 422, "{body}");
        assert_eq!(body["problems"][0]["code"], "not_found");
        assert_eq!(count().await, before_race);
    }

    // Simultaneous huddle leaves across two independent server connections gated by threads FOR UPDATE.
    let (st, hud_thr) =
        call(json!({"host":{"kind":"team","id":"t"},"members":["me","other","bot"]})).await;
    assert_eq!(st, 200, "{hud_thr}");
    let hud_tid = hud_thr["data"]["thread"]["id"].as_str().unwrap().to_owned();
    let _ = next_ws(&mut global).await;
    db.read()
        .await
        .execute(
            "INSERT INTO messages(id,thread_id,type,sender_id,payload,client_key,created_at) VALUES
              ('hud1',$1,'huddle','me','{\"startedAt\":\"2025\",\"endedAt\":null,\"people\":[{\"id\":\"me\",\"joinedAt\":\"2025\",\"leftAt\":null}]}','h1','2025-01-01T00:00:01Z')",
            &[&hud_tid],
        )
        .await
        .unwrap();
    // AI agent cannot join a huddle; human can.
    assert_eq!(
        call_as(
            "bot-secret",
            json!({"id":hud_tid,"message":{"id":"hud1","huddle":"join"}})
        )
        .await
        .1["problems"][0]["code"],
        "huddle_not_human"
    );
    let (st, joined) = call_as(
        "other-secret",
        json!({"id":hud_tid,"message":{"id":"hud1","huddle":"join"}}),
    )
    .await;
    assert_eq!(st, 200, "{joined}");
    let _ = next_ws(&mut global).await;

    // Second HTTP server on an independent DB connection so both leaves genuinely race in PostgreSQL.
    let db2 = std::sync::Arc::new(tokio::sync::RwLock::new(connect(url, schema).await));
    let app2 =
        hyperidle_server::router(hyperidle_server::Inbox::new(db2), "deployment", "1").unwrap();
    let listener2 = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr2 = listener2.local_addr().unwrap();
    let server2 = tokio::spawn(async move { axum::serve(listener2, app2).await.unwrap() });

    let block_tx = locker.transaction().await.unwrap();
    block_tx
        .query_one("SELECT 1 FROM threads WHERE id=$1 FOR UPDATE", &[&hud_tid])
        .await
        .unwrap();
    let leave_tid1 = hud_tid.clone();
    let leave_tid2 = hud_tid.clone();
    let leave1 = tokio::spawn(async move {
        support::action(
            addr,
            "adjust_thread",
            Some("secret"),
            json!({"id": leave_tid1, "message": {"id": "hud1", "huddle": "leave"}}),
        )
        .await
    });
    let leave2 = tokio::spawn(async move {
        support::action(
            addr2,
            "adjust_thread",
            Some("other-secret"),
            json!({"id": leave_tid2, "message": {"id": "hud1", "huddle": "leave"}}),
        )
        .await
    });
    wait_for_lock_waiters(&observer, schema, 2).await;
    block_tx.rollback().await.unwrap();

    let (r1, r2) = tokio::join!(leave1, leave2);
    let (st1, b1) = r1.unwrap();
    let (st2, b2) = r2.unwrap();
    assert_eq!(st1, 200, "{b1}");
    assert_eq!(st2, 200, "{b2}");

    let raw_huddle: String = observer
        .query_one("SELECT payload FROM messages WHERE id='hud1'", &[])
        .await
        .unwrap()
        .get(0);
    let huddle: Value = serde_json::from_str(&raw_huddle).unwrap();
    assert!(huddle["endedAt"].is_string(), "{huddle}");
    let people = huddle["people"].as_array().unwrap();
    assert_eq!(people.len(), 2);
    assert!(people.iter().all(|p| p["leftAt"].is_string()), "{huddle}");

    let leave_changes: Vec<Value> = observer
        .query(
            r#"SELECT "after" FROM changes WHERE object='thread' AND object_id=$1 AND kind='changed'"#,
            &[&hud_tid],
        )
        .await
        .unwrap()
        .into_iter()
        .map(|r| serde_json::from_str::<Value>(r.get(0)).unwrap())
        .filter(|a| a["message"]["huddle"] == "leave")
        .collect();
    assert_eq!(leave_changes.len(), 2, "{leave_changes:?}");
    let ended_count = leave_changes
        .iter()
        .filter(|a| a["message"]["huddleEndedAt"].is_string())
        .count();
    let open_count = leave_changes
        .iter()
        .filter(|a| a["message"]["huddleEndedAt"].is_null())
        .count();
    assert_eq!((open_count, ended_count), (1, 1), "{leave_changes:?}");

    assert_eq!(
        call(json!({"id":hud_tid,"message":{"id":"hud1","huddle":"leave"}}))
            .await
            .1["problems"][0]["code"],
        "huddle_ended"
    );

    server2.abort();
    let (_, created) = call(json!({"title":"Large thread"})).await;
    let thread = created["data"]["thread"]["id"].as_str().unwrap();
    db.read().await.execute("INSERT INTO messages(id,sender_id,thread_id,created_at,type,payload,client_key) VALUES ('large-message','me',$1,'2025','plain',json_build_object('text',repeat('z',9000000))::text,'large-key')",&[&thread]).await.unwrap();
    let metadata = async |action: &str, key: &str, body: Value| {
        support::raw_path(
            addr,
            "POST",
            &format!("/api/actions/{action}"),
            &[
                ("X-API-Key", key),
                ("Content-Type", "application/json"),
                ("X-HyperIdle-Thread-View", "metadata"),
            ],
            &body.to_string(),
        )
        .await
    };
    for (action, body) in [
        ("open_thread", json!({"id":thread})),
        ("adjust_thread", json!({"id":thread,"pinned":true})),
    ] {
        assert_eq!(
            metadata(action, "outsider-secret", body.clone()).await.0,
            422
        );
        let (status, view) = metadata(action, "secret", body).await;
        assert_eq!(status, 200);
        assert_eq!(view["data"]["thread"]["id"], thread);
        assert_eq!(view["data"]["thread"]["pinned"], action == "adjust_thread");
        assert!(view["data"]["members"].is_array());
        assert!(view["data"].get("messages").is_none());
        assert!(view.to_string().len() < 4096);
    }
    db.read().await.execute("INSERT INTO messages(id,sender_id,thread_id,created_at,type,payload,client_key) VALUES ('small-comment','me',$1,'2026','plain','{}','small-key')",&[&thread]).await.unwrap();
    for resolved in [true, false] {
        let (status, receipt) = metadata(
            "adjust_thread",
            "secret",
            json!({"id":thread,"message":{"id":"small-comment","resolved":resolved}}),
        )
        .await;
        assert_eq!(status, 200, "{receipt}");
        assert!(receipt["data"].get("messages").is_none() && receipt.to_string().len() < 4096);
        let (status, read) = support::raw_path(
            addr,
            "POST",
            "/api/reads/read_message",
            &[
                ("X-API-Key", "secret"),
                ("Content-Type", "application/json"),
            ],
            &json!({"threadId":thread,"messageId":"small-comment"}).to_string(),
        )
        .await;
        assert_eq!(status, 200, "{read}");
        let msg = &read["data"]["message"];
        assert_eq!(msg["id"], "small-comment");
        assert_eq!(msg["threadId"], thread);
        assert_eq!(msg["resolvedAt"].is_string(), resolved);
        assert!(read.to_string().len() < 4096);
    }
    let denied = json!({"id":thread,"message":{"id":"small-comment","resolved":true}});
    assert_eq!(
        metadata("adjust_thread", "outsider-secret", denied).await.0,
        422
    );
    let (status, read) = support::raw_path(
        addr,
        "POST",
        "/api/reads/read_message",
        &[
            ("X-API-Key", "outsider-secret"),
            ("Content-Type", "application/json"),
        ],
        &json!({"threadId":thread,"messageId":"small-comment"}).to_string(),
    )
    .await;
    assert_eq!(
        (status, &read["problems"][0]["code"]),
        (422, &json!("not_found"))
    );
    let row = db
        .read()
        .await
        .query_one(
            "SELECT resolved_at FROM messages WHERE id='small-comment'",
            &[],
        )
        .await
        .unwrap();
    assert!(row.get::<_, Option<String>>(0).is_none());
    let (status, created) = call(json!({"host":{"kind":"team","id":"t"}})).await;
    assert_eq!(status, 200, "{created}");
    let team = &created["data"]["thread"];
    assert_eq!(team["hostKind"], "team");
    assert_eq!(team["hostId"], "t");
    assert_eq!(team["members"], json!(["me"]));
    assert_eq!(
        support::action(
            addr,
            "open_thread",
            Some("other-secret"),
            json!({"id":team["id"]})
        )
        .await
        .0,
        200
    );
    // An applied decision and the corresponding edit commit together.
    let doc = "doc_shared";
    db.read()
        .await
        .execute(
            "UPDATE documents SET body='😀 old tail',version=7 WHERE id=$1",
            &[&doc],
        )
        .await
        .unwrap();
    for (id, start) in [("apply", 3), ("dismiss", 3), ("moved", 2), ("split", 1)] {
        let payload = json!({"text":"fix","anchor":{"id":"pin","part":doc,"label":"old","spot":{"kind":"range","start":start,"end":start+3}},"change":{"from":"old","to":"new"}});
        db.read().await.execute("INSERT INTO messages(id,sender_id,thread_id,created_at,type,payload,client_key) VALUES ($1,'me',$2,'2026','plain',$3,$1)",&[&id,&shared_doc_tid,&payload.to_string()]).await.unwrap();
    }
    let decide = |id: &str, version: i32, state: &str, start: i32| json!({"id":shared_doc_tid,"message":{"id":id,"proposal":{"state":state,"version":version,"from":"old","to":"new","start":start,"end":start+3}}});
    let (status, read) = support::raw_path(
        addr,
        "POST",
        "/api/reads/read_message",
        &[
            ("X-API-Key", "secret"),
            ("Content-Type", "application/json"),
        ],
        &json!({"threadId":shared_doc_tid,"messageId":"apply"}).to_string(),
    )
    .await;
    assert_eq!(status, 200, "{read}");
    assert_eq!(read["data"]["documentVersion"], 7);
    assert_eq!(
        read["data"]["message"]["payload"]["anchor"]["spot"]["start"],
        3
    );
    let mut changed = decide("apply", 7, "applied", 3);
    changed["message"]["proposal"]["to"] = json!("unseen");
    assert_eq!(call(changed).await.0, 422);
    let mut denied = decide("apply", 7, "applied", 3);
    denied["id"] = json!(bot_doc_tid);
    assert_eq!(call_as("outsider-secret", denied).await.0, 422);
    let (status, reply) = call(decide("dismiss", 7, "dismissed", 3)).await;
    assert_eq!(status, 200, "{reply}");
    for (id, v, start) in [
        ("apply", 6, 3),
        ("moved", 7, 2),
        ("split", 7, 1),
        ("apply", 7, 4),
    ] {
        assert_eq!(call(decide(id, v, "applied", start)).await.0, 422);
    }
    let read_doc = || async {
        let row = db
            .read()
            .await
            .query_one("SELECT body,version FROM documents WHERE id=$1", &[&doc])
            .await
            .unwrap();
        (row.get::<_, String>(0), row.get::<_, i32>(1))
    };
    assert_eq!(read_doc().await, ("😀 old tail".into(), 7));
    // Lost access, redaction and deletion refuse before either row changes.
    for (block, restore, code) in [
        (
            "UPDATE documents SET scope_kind='user',scope_id='other' WHERE id='doc_shared'",
            "UPDATE documents SET scope_kind='factory',scope_id=NULL WHERE id='doc_shared'",
            "not_found",
        ),
        (
            "UPDATE messages SET redacted_at='2026' WHERE id='apply'",
            "UPDATE messages SET redacted_at=NULL WHERE id='apply'",
            "message_changed",
        ),
        (
            "UPDATE messages SET deleted_at='2026' WHERE id='apply'",
            "UPDATE messages SET deleted_at=NULL WHERE id='apply'",
            "message_changed",
        ),
    ] {
        db.read().await.batch_execute(block).await.unwrap();
        let (status, reply) = call(decide("apply", 7, "applied", 3)).await;
        assert_eq!((status, &reply["problems"][0]["code"]), (422, &json!(code)));
        db.read().await.batch_execute(restore).await.unwrap();
    }
    let doc_changes = || async {
        db.read()
            .await
            .query_one(
                "SELECT count(*) FROM changes WHERE object='document' AND object_id=$1",
                &[&doc],
            )
            .await
            .unwrap()
            .get::<_, i64>(0)
    };
    let before = doc_changes().await;
    let req = decide("apply", 7, "applied", 3);
    db.read().await.batch_execute("ALTER TABLE messages ADD CONSTRAINT refuse_settle CHECK(id <> 'apply' OR payload NOT LIKE '%settled%')").await.unwrap();
    assert_eq!(call(req.clone()).await.0, 500);
    assert_eq!(read_doc().await, ("😀 old tail".into(), 7));
    db.read()
        .await
        .batch_execute("ALTER TABLE messages DROP CONSTRAINT refuse_settle")
        .await
        .unwrap();
    let (status, reply) = call(req.clone()).await;
    assert_eq!(status, 200, "{reply}");
    assert_eq!(read_doc().await, ("😀 new tail".into(), 8));
    assert_eq!(call(req).await.0, 422);
    assert_eq!(read_doc().await, ("😀 new tail".into(), 8));
    assert_eq!(doc_changes().await, before + 1);
    for (id, state) in [("apply", "applied"), ("dismiss", "dismissed")] {
        let row = db
            .read()
            .await
            .query_one(
                "SELECT payload::jsonb #>> '{change,settled,state}' FROM messages WHERE id=$1",
                &[&id],
            )
            .await
            .unwrap();
        assert_eq!(row.get::<_, String>(0), state);
    }

    // An ordinary edit already in progress wins; the waiting apply must not deadlock it.
    let payload = json!({"text":"fix","anchor":{"id":"pin","part":doc,"label":"old","spot":{"kind":"range","start":3,"end":6}},"change":{"from":"old","to":"new"}});
    db.read().await.execute("INSERT INTO messages(id,sender_id,thread_id,created_at,type,payload,client_key) VALUES ('race','me',$1,'2026','plain',$2,'race')",&[&shared_doc_tid,&payload.to_string()]).await.unwrap();
    db.read()
        .await
        .batch_execute("UPDATE documents SET body='😀 old tail',version=20 WHERE id='doc_shared'")
        .await
        .unwrap();
    const EDIT_LOCK: &str = "SELECT pg_advisory_xact_lock(104730,hashtext(current_schema()))";
    let edit = locker.transaction().await.unwrap();
    edit.query_one(EDIT_LOCK, &[]).await.unwrap();
    let request = decide("race", 20, "applied", 3);
    let waiting = tokio::spawn(async move {
        support::action(addr, "adjust_thread", Some("secret"), request).await
    });
    wait_for_lock_waiters(&observer, schema, 1).await;
    edit.execute("UPDATE documents SET version=21 WHERE id='doc_shared'", &[])
        .await
        .unwrap();
    edit.commit().await.unwrap();
    let (status, reply) = waiting.await.unwrap();
    assert_eq!(status, 422, "{reply}");
    assert_eq!(reply["problems"][0]["code"], "stale");
    assert_eq!(read_doc().await, ("😀 old tail".into(), 21));

    // Two people changing members at once keep both changes, whichever is first.
    let room = call(json!({"members":["other"]})).await.1["data"]["thread"]["id"].clone();
    let room = room.as_str().unwrap();
    let member_db = std::sync::Arc::new(tokio::sync::RwLock::new(connect(url, schema).await));
    let member_app =
        hyperidle_server::router(hyperidle_server::Inbox::new(member_db), "deployment", "1")
            .unwrap();
    let member_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let member_addr = member_listener.local_addr().unwrap();
    let member_server =
        tokio::spawn(async move { axum::serve(member_listener, member_app).await.unwrap() });
    let gate = locker.transaction().await.unwrap();
    gate.query_one("SELECT id FROM threads WHERE id=$1 FOR UPDATE", &[&room])
        .await
        .unwrap();
    let writes = [
        (addr, json!({"id":room,"members":["me","other","bot"]})),
        (member_addr, json!({"id":room,"members":["me","outsider"]})),
    ]
    .map(|(to, request)| {
        tokio::spawn(
            async move { support::action(to, "adjust_thread", Some("secret"), request).await },
        )
    });
    wait_for_lock_waiters(&observer, schema, 2).await;
    gate.commit().await.unwrap();
    for write in writes {
        let (status, reply) = write.await.unwrap();
        assert_eq!(status, 200, "{reply}");
    }
    let opened = support::action(addr, "open_thread", Some("secret"), json!({"id":room})).await;
    // Each writer gives the whole list, so the later one decides it.
    let mut kept: Vec<String> =
        serde_json::from_value(opened.1["data"]["thread"]["members"].clone()).unwrap();
    kept.sort();
    assert!(
        kept == ["bot", "me", "other"] || kept == ["me", "outsider"],
        "{kept:?}"
    );
    member_server.abort();
    for (input, expected_code) in [
        (json!({"id":room,"addMembers":["bot"]}), "unrecognized_keys"),
        (
            json!({"id":room,"removeMembers":["bot"]}),
            "unrecognized_keys",
        ),
        (json!({"id":room,"members":[]}), "too_small"),
    ] {
        let (status, reply) = call(input).await;
        assert_eq!(status, 400, "{reply}");
        assert_eq!(reply["code"], "VALIDATION_ERROR", "{reply}");
        assert_eq!(
            reply["details"]["issues"][0]["code"], expected_code,
            "{reply}"
        );
    }
    // Unknown people in members are stored verbatim (matching the old server).
    let (status, with_unknown) =
        call(json!({"id":room,"members":["me","ghost-user","ghost-user"]})).await;
    assert_eq!(status, 200, "{with_unknown}");
    assert_eq!(
        with_unknown["data"]["thread"]["members"],
        json!(["me", "ghost-user"])
    );

    // Duplicate requests racing on separate connections edit once.
    let db3 = std::sync::Arc::new(tokio::sync::RwLock::new(connect(url, schema).await));
    let app3 =
        hyperidle_server::router(hyperidle_server::Inbox::new(db3), "deployment", "1").unwrap();
    let listener3 = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr3 = listener3.local_addr().unwrap();
    let server3 = tokio::spawn(async move { axum::serve(listener3, app3).await.unwrap() });
    let gate = locker.transaction().await.unwrap();
    gate.query_one(EDIT_LOCK, &[]).await.unwrap();
    let [first, second] = [addr, addr3].map(|to| {
        let request = decide("race", 21, "applied", 3);
        tokio::spawn(
            async move { support::action(to, "adjust_thread", Some("secret"), request).await },
        )
    });
    wait_for_lock_waiters(&observer, schema, 2).await;
    gate.rollback().await.unwrap();
    let mut statuses = [first.await.unwrap().0, second.await.unwrap().0];
    statuses.sort();
    assert_eq!(statuses, [200, 422]);
    assert_eq!(read_doc().await, ("😀 new tail".into(), 22));
    server3.abort();
    server.abort();
}
