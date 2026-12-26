//! Editing, answering, repeating and waking, as the old server does them.
#[path = "support/sockets.rs"]
mod sockets;
mod support;
use serde_json::{Value, json};
use sockets::*;
use tokio::net::TcpListener;

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn messages_follow_the_old_rules() {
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
        r#"SET search_path=public;
           INSERT INTO users(id,name,kind,role,status,created_at,key_hash) VALUES
             ('me','Me','human','member','active','2025',encode(sha256('me'),'hex')),
             ('other','Other','human','member','active','2025',encode(sha256('other'),'hex')),
             ('bot','Bot','ai','agent','active','2025',encode(sha256('bot'),'hex')),
             ('helper','Helper','ai','agent','active','2025',encode(sha256('helper'),'hex')),
             ('system:propagation','HyperIdle','ai','system','active','2025',encode(sha256('system'),'hex'));
           INSERT INTO teams(id,name,created_at,is_global) VALUES ('t','Team','2025',false);
           INSERT INTO user_teams(user_id,team_id) VALUES ('me','t'),('other','t'),('bot','t'),('helper','t');
           INSERT INTO threads(id,participants,created_at,host_kind,host_id,initiator_id,last_active_at) VALUES
             ('thr','["me","other","bot","helper"]','2025','team','t','me','2025'),
             ('pair','["me","bot"]','2025','team','t','me','2025'),
             ('away','["me","other"]','2025','team','t','me','2025');"#,
    )
    .await
    .unwrap();
    let db = std::sync::Arc::new(tokio::sync::RwLock::new(db));
    let app = hyperidle_server::router(hyperidle_server::Inbox::new(db.clone()), "deployment", "1")
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let send = async |key: &str, input: Value| {
        support::action(addr, "send_message", Some(key), input).await
    };
    let ok = async |key: &str, input: Value| {
        let (status, body) = send(key, input).await;
        assert_eq!(status, 200, "{body}");
        body["data"]["message"].clone()
    };
    let refused = async |key: &str, input: Value| {
        let (status, body) = send(key, input).await;
        assert_eq!(status, 422, "{body}");
        body["problems"][0]["code"].as_str().unwrap().to_owned()
    };
    let sql = async |statement: &str| db.read().await.batch_execute(statement).await.unwrap();
    let woken = async |message: &Value| -> Vec<String> {
        db.read()
            .await
            .query(
                "SELECT user_id FROM inbox WHERE key='message:'||$1 ORDER BY user_id",
                &[&message["id"].as_str().unwrap()],
            )
            .await
            .unwrap()
            .iter()
            .map(|r| r.get(0))
            .collect()
    };
    let resolved = async |thread: &str| -> bool {
        db.read()
            .await
            .query_one(
                "SELECT resolved_at IS NOT NULL FROM threads WHERE id=$1",
                &[&thread],
            )
            .await
            .unwrap()
            .get(0)
    };

    let plain = json!({"text":"Words"});
    let review = json!({"review":{"title":"Ready","reasoning":["Done"],"parts":[{"id":"p","kind":"text","label":"L","title":"T","body":"Hi"}]}});
    let question =
        json!({"questionnaire":{"title":"Pick","question":"Which?","options":["A","B"]}});
    let with = |base: &Value, thread: &str| {
        let mut input = base.clone();
        input["threadId"] = json!(thread);
        input
    };

    // Any message may be edited into any other kind (full 6x6 matrix including huddle/answer/verdict).
    let asked = ok("other", with(&question, "thr")).await;
    let card = ok("other", with(&review, "thr")).await;
    let answer = json!({"answer":{"resolvesMessageId":asked["id"],"option":"A"}});
    let verdict = json!({"verdict":{"resolvesMessageId":card["id"],"decision":"approve"}});
    let huddle_body = json!({"huddle":{}});
    let all_kinds = [
        ("plain", &plain),
        ("review", &review),
        ("questionnaire", &question),
        ("answer", &answer),
        ("verdict", &verdict),
        ("huddle", &huddle_body),
    ];
    for (from_kind, from) in all_kinds {
        for (into_kind, into) in all_kinds {
            sql("UPDATE messages SET resolved_at=NULL").await;
            sql(r#"UPDATE messages SET payload=jsonb_set(payload::jsonb,'{endedAt}','"2025"')::text WHERE type='huddle'"#).await;
            let message = ok("me", with(from, "thr")).await;
            let orig_key = message["clientKey"].clone();
            let mut input = with(into, "thr");
            input["messageId"] = message["id"].clone();
            if from_kind == "huddle" && into_kind == "huddle" {
                // A live huddle cannot be edited into a second live huddle; ending it first allows it.
                assert_eq!(refused("me", input.clone()).await, "huddle_already_live");
                sql(&format!(
                    r#"UPDATE messages SET payload=jsonb_set(payload::jsonb,'{{endedAt}}','"2025"')::text WHERE id='{}'"#,
                    message["id"].as_str().unwrap()
                ))
                .await;
            }
            if from_kind == "answer" && into_kind == "answer"
                || from_kind == "verdict" && into_kind == "verdict"
            {
                // Target was resolved when `message` was created; reset so the edit can resolve it.
                sql("UPDATE messages SET resolved_at=NULL").await;
            }
            let edited = ok("me", input).await;
            assert_eq!(edited["id"], message["id"], "{from_kind} -> {into_kind}");
            assert_eq!(edited["type"], into_kind, "{from_kind} -> {into_kind}");
            assert_eq!(
                edited["clientKey"], orig_key,
                "clientKey stays on {from_kind} -> {into_kind}"
            );
            if from_kind == "huddle" && into_kind == "plain" {
                assert_eq!(edited["payload"]["huddle"], message["id"]);
            }
        }
    }
    sql(r#"UPDATE messages SET payload=jsonb_set(payload::jsonb,'{endedAt}','"2025"')::text WHERE type='huddle'"#).await;

    // Editing a message preserves its own resolvedAt; editing another user's message fails before link checks.
    let mut own_resolved = ok("me", with(&plain, "thr")).await;
    sql(&format!(
        "UPDATE messages SET resolved_at='2025-01-01T00:00:00Z' WHERE id='{}'",
        own_resolved["id"].as_str().unwrap()
    ))
    .await;
    own_resolved = ok(
        "me",
        json!({"threadId":"thr","messageId":own_resolved["id"],"text":"Still resolved"}),
    )
    .await;
    assert_eq!(own_resolved["resolvedAt"], "2025-01-01T00:00:00Z");
    assert_eq!(
        refused(
            "other",
            json!({
                "threadId": "thr",
                "messageId": own_resolved["id"],
                "text": "Hijack",
                "anchor": {"id": "a", "part": "p", "label": "L", "review": "missing-review"}
            })
        )
        .await,
        "not_your_message"
    );

    // What a reply may not resolve.
    sql("UPDATE messages SET resolved_at=NULL").await;
    let mine = ok("me", with(&review, "thr")).await;
    let approve = |id: &Value| json!({"threadId":"thr","verdict":{"resolvesMessageId":id,"decision":"approve"}});
    assert_eq!(
        refused("bot", approve(&mine["id"])).await,
        "verdict_not_human"
    );
    assert_eq!(refused("me", approve(&mine["id"])).await, "verdict_self");
    assert_eq!(
        refused("me", approve(&asked["id"])).await,
        "verdict_not_review"
    );
    let mut foreign = approve(&mine["id"]);
    foreign["threadId"] = json!("away");
    assert_eq!(refused("other", foreign).await, "verdict_foreign_review");
    assert_eq!(
        refused(
            "other",
            json!({"threadId":"thr","verdict":{"resolvesMessageId":mine["id"],"decision":"reject"}})
        )
        .await,
        "reject_needs_reason"
    );
    assert_eq!(
        refused(
            "me",
            json!({"threadId":"thr","answer":{"resolvesMessageId":asked["id"],"option":"C"}})
        )
        .await,
        "answer_unknown_option"
    );
    let comment = |part: &str, card: &Value| json!({"threadId":"thr","text":"Here","anchor":{"id":"a","part":part,"label":"L","review":card}});
    ok("me", comment("p", &mine["id"])).await;
    assert_eq!(
        refused("me", comment("gone", &mine["id"])).await,
        "pin_part_unknown"
    );
    let retry = |previous: &Value, thread: &str| {
        let mut input = with(&review, thread);
        input["review"]["previousReviewId"] = previous.clone();
        input
    };
    ok("me", retry(&mine["id"], "thr")).await;
    assert_eq!(
        refused("me", retry(&mine["id"], "away")).await,
        "previous_review_unknown"
    );

    // A deleted card is still there for later rounds, comments and verdicts.
    sql(&format!(
        "UPDATE messages SET deleted_at='2025' WHERE id='{}'",
        mine["id"].as_str().unwrap()
    ))
    .await;
    ok("me", retry(&mine["id"], "thr")).await;
    ok("me", comment("p", &mine["id"])).await;
    ok("other", approve(&mine["id"])).await;
    assert_eq!(refused("other", approve(&mine["id"])).await, "verdict_race");

    // A redacted card has no words left to point at.
    let gone = ok("me", with(&review, "thr")).await;
    sql(&format!(
        r#"UPDATE messages SET redacted_at='2025',payload='{{"redacted":true}}' WHERE id='{}'"#,
        gone["id"].as_str().unwrap()
    ))
    .await;
    assert_eq!(
        refused("me", retry(&gone["id"], "thr")).await,
        "previous_review_unknown"
    );
    assert_eq!(
        refused("me", comment("p", &gone["id"])).await,
        "anchor_review_unknown"
    );

    // Approving and answering resolve a conversation; rejecting opens it again.
    sql("UPDATE messages SET resolved_at='2025' WHERE type IN ('review','questionnaire')").await;
    let first = ok("me", with(&review, "away")).await;
    let verdict = |id: &Value, decision: &str| json!({"threadId":"away","verdict":{"resolvesMessageId":id,"decision":decision,"note":"Why"}});
    ok("other", verdict(&first["id"], "reject")).await;
    assert!(!resolved("away").await);
    let second = ok("me", with(&review, "away")).await;
    ok("other", verdict(&second["id"], "approve")).await;
    assert!(resolved("away").await);
    let asked_again = ok("me", with(&question, "away")).await;
    assert!(!resolved("away").await);
    ok(
        "other",
        json!({"threadId":"away","answer":{"resolvesMessageId":asked_again["id"],"option":"A"}}),
    )
    .await;
    assert!(resolved("away").await);
    let withdrawn = ok("me", with(&review, "away")).await;
    let mut taken_back = with(&plain, "away");
    taken_back["messageId"] = withdrawn["id"].clone();
    ok("me", taken_back).await;
    assert!(!resolved("away").await);

    // Who a message wakes.
    let said = ok("me", json!({"threadId":"thr","text":"Anyone?"})).await;
    assert!(woken(&said).await.is_empty());
    let both = ok("me", json!({"threadId":"thr","text":"@Bot @Helper go"})).await;
    assert_eq!(woken(&both).await, ["bot", "helper"]);
    let person = ok("me", json!({"threadId":"thr","text":"@Other look"})).await;
    assert!(woken(&person).await.is_empty());
    let own = ok("bot", json!({"threadId":"pair","text":"@Bot me"})).await;
    assert!(woken(&own).await.is_empty());
    let note = ok("system", json!({"threadId":"pair","text":"Notice"})).await;
    assert!(woken(&note).await.is_empty());
    let direct = ok("me", json!({"threadId":"pair","text":"Hi"})).await;
    assert_eq!(woken(&direct).await, ["bot"]);
    // An agent hears the reply when its latest message asked the sender.
    // A properly redacted latest message blocks falling back to an earlier ask, while a deleted one falls back.
    let earlier_ask = ok("bot", json!({"threadId":"thr","text":"@Me first?"})).await;
    let ask = ok("bot", json!({"threadId":"thr","text":"@Me which?"})).await;
    let reply = ok("me", json!({"threadId":"thr","text":"That one"})).await;
    assert_eq!(woken(&reply).await, ["bot"]);
    sql(&format!(
        "UPDATE messages SET redacted_at='2025' WHERE id='{}'",
        ask["id"].as_str().unwrap()
    ))
    .await;
    let after_redaction_mark = ok("me", json!({"threadId":"thr","text":"Still"})).await;
    assert_eq!(woken(&after_redaction_mark).await, ["bot"]);
    sql(&format!(
        r#"UPDATE messages SET payload='{{"redacted":true,"redactedBy":"me","redactedAt":"2025","reason":"x"}}' WHERE id='{}'"#,
        ask["id"].as_str().unwrap()
    ))
    .await;
    let after_full_redaction = ok("me", json!({"threadId":"thr","text":"Hidden"})).await;
    assert!(woken(&after_full_redaction).await.is_empty());
    sql(&format!(
        "UPDATE messages SET deleted_at='2025' WHERE id='{}'",
        ask["id"].as_str().unwrap()
    ))
    .await;
    let after_delete_fallback = ok("me", json!({"threadId":"thr","text":"Back to first"})).await;
    assert_eq!(woken(&after_delete_fallback).await, ["bot"]);
    sql(&format!(
        "UPDATE messages SET deleted_at='2025' WHERE id='{}'",
        earlier_ask["id"].as_str().unwrap()
    ))
    .await;
    let after_delete = ok("me", json!({"threadId":"thr","text":"And now"})).await;
    assert!(woken(&after_delete).await.is_empty());

    // Editing a message to add mentions wakes newly mentioned agents once; outsider joining a team of 2 wakes nobody.
    let quiet = ok("me", json!({"threadId":"thr","text":"Just notes"})).await;
    assert!(woken(&quiet).await.is_empty());
    let edited_bot = ok(
        "me",
        json!({"threadId":"thr","messageId":quiet["id"],"text":"@Bot take a look"}),
    )
    .await;
    assert_eq!(woken(&edited_bot).await, ["bot"]);
    let edited_both = ok(
        "me",
        json!({"threadId":"thr","messageId":quiet["id"],"text":"@Bot @Helper take a look"}),
    )
    .await;
    assert_eq!(woken(&edited_both).await, ["bot", "helper"]);
    let bot_wakes: i64 = db
        .read()
        .await
        .query_one(
            "SELECT count(*) FROM inbox WHERE user_id='bot' AND key='message:'||$1",
            &[&quiet["id"].as_str().unwrap()],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(bot_wakes, 1);
    let outsider_in_pair = ok("other", json!({"threadId":"pair","text":"Joining"})).await;
    assert!(woken(&outsider_in_pair).await.is_empty());

    // An agent may open a conversation with a huddle, not start one in it later.
    let huddle = ok("bot", json!({"recipients":["other"],"huddle":{}})).await;
    assert_eq!(huddle["type"], "huddle");
    assert_eq!(
        refused("bot", json!({"threadId":huddle["threadId"],"huddle":{}})).await,
        "huddle_not_human"
    );

    // A repeat under the same key gets the first message back, also when the
    // server added to it or it was deleted since.
    for input in [
        json!({"threadId":"thr","text":"@Bot again","clientKey":"repeat-mention"}),
        json!({"threadId":"away","huddle":{},"clientKey":"repeat-huddle"}),
    ] {
        sql(r#"UPDATE messages SET payload=jsonb_set(payload::jsonb,'{endedAt}','"2025"')::text WHERE type='huddle'"#).await;
        let first = ok("me", input.clone()).await;
        assert_eq!(ok("me", input.clone()).await["id"], first["id"]);
        sql(&format!(
            "UPDATE messages SET deleted_at='2025' WHERE id='{}'",
            first["id"].as_str().unwrap()
        ))
        .await;
        assert_eq!(ok("me", input).await["id"], first["id"]);
    }
    assert_eq!(
        refused(
            "me",
            json!({"threadId":"thr","text":"@Helper again","clientKey":"repeat-mention"})
        )
        .await,
        "idempotency_conflict"
    );
    sql(r#"UPDATE messages SET redacted_at='2025',payload='{"redacted":true}' WHERE client_key IN ('repeat-mention','repeat-huddle')"#).await;
    assert_eq!(
        refused(
            "me",
            json!({"threadId":"thr","text":"@Bot again","clientKey":"repeat-mention"})
        )
        .await,
        "idempotency_conflict"
    );
    assert_eq!(
        refused(
            "me",
            json!({"threadId":"away","huddle":{},"clientKey":"repeat-huddle"})
        )
        .await,
        "idempotency_conflict"
    );
    // Repeat after editing the original message conflicts with the old text and matches the edited text.
    let editable = ok(
        "me",
        json!({"threadId":"thr","text":"Before edit","clientKey":"repeat-edited"}),
    )
    .await;
    ok(
        "me",
        json!({"threadId":"thr","messageId":editable["id"],"text":"After edit"}),
    )
    .await;
    assert_eq!(
        refused(
            "me",
            json!({"threadId":"thr","text":"Before edit","clientKey":"repeat-edited"})
        )
        .await,
        "idempotency_conflict"
    );
    assert_eq!(
        ok(
            "me",
            json!({"threadId":"thr","text":"After edit","clientKey":"repeat-edited"})
        )
        .await["id"],
        editable["id"]
    );

    // An agent's card needs a task.
    let (status, body) = support::raw_path(
        addr,
        "POST",
        "/api/actions/send_message",
        &[
            ("Content-Type", "application/json"),
            ("X-API-Key", "bot"),
            ("X-HyperIdle-Run", r#"{"sessionId":"s"}"#),
        ],
        &with(&review, "thr").to_string(),
    )
    .await;
    assert_eq!(status, 422, "{body}");
    assert_eq!(
        body["problems"][0]["message"],
        "A review belongs to a task. Create the task first (create_task), do the work on it, then send the review with its taskId."
    );

    server.abort();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn follow_on_steps_propagation_parallel_races_and_lost_connection() {
    support::migrated(exercise_follow_on_and_races);
}

async fn exercise_follow_on_and_races(url: &str, schema: &str) {
    let connect = async || {
        let (db, conn) = url
            .parse::<tokio_postgres::Config>()
            .unwrap()
            .dbname(schema)
            .connect(tokio_postgres::NoTls)
            .await
            .unwrap();
        tokio::spawn(conn);
        db
    };
    let db = connect().await;
    db.batch_execute(
        r#"SET search_path=public;
           INSERT INTO users(id,name,kind,role,status,created_at,key_hash) VALUES
             ('me','Me','human','member','active','2025',encode(sha256('me'),'hex')),
             ('other','Other','human','member','active','2025',encode(sha256('other'),'hex')),
             ('bot','Bot','ai','agent','active','2025',encode(sha256('bot'),'hex')),
             ('system:propagation','HyperIdle','ai','system','active','2025',NULL);
           INSERT INTO teams(id,name,created_at,is_global) VALUES ('t','Team','2025',false);
           INSERT INTO user_teams(user_id,team_id) VALUES ('me','t'),('other','t'),('bot','t');
           INSERT INTO documents(id,scope_kind,scope_id,title,body,format,status,version,slot,updated_by,created_at,updated_at) VALUES
             ('doc1','factory',NULL,'Doc','old text','markdown','active',1,'ordinary','me','2025','2025');
           INSERT INTO threads(id,participants,created_at,host_kind,host_id,initiator_id,last_active_at) VALUES
             ('thr','["me","other","bot"]','2025','team','t','me','2025'),
             ('dep-thr','["me","other","bot"]','2025','team','t','me','2025'),
             ('root-thr','["me","other"]','2025','team','t','me','2025'),
             ('rev-root-thr','["me","other"]','2025','team','t','me','2025'),
             ('doc-thr','["me","other"]','2025','document','doc1','me','2025');
           INSERT INTO tasks(id,parent_task_id,team_id,owner_agent_id,title,state,dependencies,thread_id,done_when,created_at,updated_at) VALUES
             ('root',NULL,'t',NULL,'Root','in_progress',NULL,'root-thr','[]','2025','2025'),
             ('mid','root','t',NULL,'Mid','in_progress',NULL,'thr','[]','2025','2025'),
             ('leaf','mid','t',NULL,'Leaf','in_progress',NULL,'thr','[{"id":"c1","what":"ok","by":"review","how":null,"state":"open"}]','2025','2025'),
             ('dep1',NULL,'t','bot','Dep1','hold','["leaf"]','dep-thr','[]','2025','2025'),
             ('dep2',NULL,'t','bot','Dep2','hold','["leaf"]','dep-thr','[]','2025','2025'),
             ('dep3',NULL,'t','bot','Dep3','hold','["leaf"]','dep-thr','[]','2025','2025'),
             ('rev-root',NULL,'t',NULL,'RevRoot','in_progress',NULL,'rev-root-thr','[{"id":"r1","what":"ship","by":"review","how":null,"state":"open"}]','2025','2025'),
             ('rev-leaf','rev-root','t',NULL,'RevLeaf','in_progress',NULL,'thr','[{"id":"c1","what":"ok","by":"review","how":null,"state":"open"}]','2025','2025'),
             ('done-task',NULL,'t',NULL,'DoneTask','done',NULL,'thr','[]','2025','2025'),
             ('open-dep',NULL,'t',NULL,'OpenDep','in_progress',NULL,'thr','[]','2025','2025'),
             ('blocked-task',NULL,'t',NULL,'Blocked','in_progress','["open-dep"]','thr','[]','2025','2025'),
             ('settle-ok',NULL,'t',NULL,'SettleOk','in_progress',NULL,'thr','[{"id":"c1","what":"ok","by":"review","how":null,"state":"open"}]','2025','2025'),
             ('lost-task',NULL,'t',NULL,'Lost','in_progress',NULL,'thr','[{"id":"c1","what":"ok","by":"review","how":null,"state":"open"}]','2025','2025');"#,
    )
    .await
    .unwrap();
    let db = std::sync::Arc::new(tokio::sync::RwLock::new(db));
    let app1 =
        hyperidle_server::router(hyperidle_server::Inbox::new(db.clone()), "deployment", "1")
            .unwrap();
    let l1 = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr1 = l1.local_addr().unwrap();
    let srv1 = tokio::spawn(async move { axum::serve(l1, app1).await.unwrap() });

    let db2 = std::sync::Arc::new(tokio::sync::RwLock::new(connect().await));
    let app2 =
        hyperidle_server::router(hyperidle_server::Inbox::new(db2), "deployment", "1").unwrap();
    let l2 = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr2 = l2.local_addr().unwrap();
    let srv2 = tokio::spawn(async move { axum::serve(l2, app2).await.unwrap() });

    // 1. Deleted or redacted proposal cannot be applied via message.proposal.
    for (id, col) in [("prop-del", "deleted_at"), ("prop-red", "redacted_at")] {
        let payload = json!({"text":"secret","anchor":{"id":"p1","part":"doc1","label":"old","spot":{"kind":"range","start":0,"end":3}},"change":{"from":"old","to":"NEW"}});
        db.read()
            .await
            .execute(
                &format!("INSERT INTO messages(id,sender_id,thread_id,created_at,type,payload,client_key,{col}) VALUES ($1,'me','doc-thr','2025','plain',$2,$1,'2025')"),
                &[&id, &payload.to_string()],
            )
            .await
            .unwrap();
        let (st, res) = support::action(
            addr1,
            "adjust_thread",
            Some("me"),
            json!({"id":"doc-thr","message":{"id":id,"proposal":{"state":"applied","version":1,"from":"old","to":"NEW","start":0,"end":3}}}),
        )
        .await;
        assert_eq!(st, 422, "{res}");
        assert_eq!(res["problems"][0]["code"], "stale");
    }
    assert_eq!(
        db.read()
            .await
            .query_one("SELECT body FROM documents WHERE id='doc1'", &[])
            .await
            .unwrap()
            .get::<_, String>(0),
        "old text"
    );

    // 2. Approving finishes task, frees non-failing dependents (middle fails), finishes parents, and asks "Confirm shipping?".
    //    First send an older card and a current card on leaf; approving the older card moves nothing.
    let (st, old_card) = support::action(
        addr1,
        "send_message",
        Some("me"),
        json!({"threadId":"thr","review":{"title":"Old","reasoning":[],"taskId":"leaf"}}),
    )
    .await;
    assert_eq!(st, 200, "{old_card}");
    let (st, cur_card) = support::action(
        addr1,
        "send_message",
        Some("me"),
        json!({"threadId":"thr","review":{"title":"Current","reasoning":[],"taskId":"leaf"}}),
    )
    .await;
    assert_eq!(st, 200, "{cur_card}");
    let (st, _) = support::action(
        addr1,
        "send_message",
        Some("other"),
        json!({"threadId":"thr","verdict":{"decision":"approve","resolvesMessageId":old_card["data"]["message"]["id"]}}),
    )
    .await;
    assert_eq!(st, 200);
    assert_eq!(
        db.read()
            .await
            .query_one("SELECT state FROM tasks WHERE id='leaf'", &[])
            .await
            .unwrap()
            .get::<_, String>(0),
        "review"
    );

    // Fail the middle dependent (dep2) on inbox write; dep1 & dep3 must still wake, dep2 must stay quiet, and root must get "Confirm shipping?".
    db.read()
        .await
        .batch_execute(
            "ALTER TABLE inbox ADD CONSTRAINT fail_dep2 CHECK(object_id <> 'dep2') NOT VALID",
        )
        .await
        .unwrap();
    let mut ws_tasks = ws_connect(addr1, "me", &["tasks", "task:dep2"]).await;
    let mut ws_bot = ws_connect(addr1, "bot", &["user:bot"]).await;
    let (st, approved) = support::action(
        addr1,
        "send_message",
        Some("other"),
        json!({"threadId":"thr","verdict":{"decision":"approve","resolvesMessageId":cur_card["data"]["message"]["id"]}}),
    )
    .await;
    assert_eq!(st, 200, "{approved}");
    let states = db
        .read()
        .await
        .query_one(
            "SELECT (SELECT state FROM tasks WHERE id='leaf'),
                    (SELECT state FROM tasks WHERE id='mid'),
                    (SELECT state FROM tasks WHERE id='root'),
                    (SELECT state FROM tasks WHERE id='dep1'),
                    (SELECT state FROM tasks WHERE id='dep2'),
                    (SELECT state FROM tasks WHERE id='dep3'),
                    (SELECT count(*) FROM changes WHERE object_id='dep2'),
                    (SELECT count(*) FROM inbox WHERE object_id='dep2')",
            &[],
        )
        .await
        .unwrap();
    assert_eq!(states.get::<_, &str>(0), "done");
    assert_eq!(states.get::<_, &str>(1), "done");
    assert_eq!(states.get::<_, &str>(2), "done");
    assert_eq!(states.get::<_, &str>(3), "accepted");
    assert_eq!(states.get::<_, &str>(4), "hold");
    assert_eq!(states.get::<_, &str>(5), "accepted");
    assert_eq!(states.get::<_, i64>(6), 0);
    assert_eq!(states.get::<_, i64>(7), 0);
    // Zero WS frames for dep2.
    while let Ok(Some(Ok(tokio_tungstenite::tungstenite::Message::Text(txt)))) =
        tokio::time::timeout(
            std::time::Duration::from_millis(120),
            futures_util::StreamExt::next(&mut ws_tasks),
        )
        .await
    {
        assert!(!txt.contains("dep2"), "refused step leaked WS frame: {txt}");
    }
    let mut woken_objs = vec![];
    for _ in 0..2 {
        let frame = next_ws(&mut ws_bot).await;
        let obj: String = db
            .read()
            .await
            .query_one(
                "SELECT object_id FROM inbox WHERE id=$1",
                &[&frame["data"]["id"].as_str().unwrap()],
            )
            .await
            .unwrap()
            .get(0);
        woken_objs.push(obj);
    }
    woken_objs.sort();
    assert_eq!(woken_objs, ["dep1", "dep3"]);
    expect_no_ws(&mut ws_bot).await;
    db.read()
        .await
        .batch_execute("ALTER TABLE inbox DROP CONSTRAINT fail_dep2")
        .await
        .unwrap();

    // Ship card on already-done root can be approved and keeps root done.
    let ship_done_id: String = db
        .read()
        .await
        .query_one(
            "SELECT id FROM messages WHERE thread_id='root-thr' AND client_key='propagation-ship-root'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    let (st, _) = support::action(
        addr1,
        "send_message",
        Some("me"),
        json!({"threadId":"root-thr","verdict":{"decision":"approve","resolvesMessageId":ship_done_id}}),
    )
    .await;
    assert_eq!(st, 200);
    assert_eq!(
        db.read()
            .await
            .query_one("SELECT state FROM tasks WHERE id='root'", &[])
            .await
            .unwrap()
            .get::<_, String>(0),
        "done"
    );

    // 3. Root with unmet review line moves to review on "Confirm shipping?", and approving the ship card itself finishes root!
    let (st, r_card) = support::action(
        addr1,
        "send_message",
        Some("me"),
        json!({"threadId":"thr","review":{"title":"Leaf done","reasoning":[],"taskId":"rev-leaf"}}),
    )
    .await;
    assert_eq!(st, 200, "{r_card}");
    let (st, _) = support::action(
        addr1,
        "send_message",
        Some("other"),
        json!({"threadId":"thr","verdict":{"decision":"approve","resolvesMessageId":r_card["data"]["message"]["id"]}}),
    )
    .await;
    assert_eq!(st, 200);
    let (rev_root_state, ship_id): (String, Option<String>) = {
        let r = db
            .read()
            .await
            .query_one(
                "SELECT state, review_message_id FROM tasks WHERE id='rev-root'",
                &[],
            )
            .await
            .unwrap();
        (r.get(0), r.get(1))
    };
    assert_eq!(rev_root_state, "review");
    let ship_id = ship_id.expect("ship card sets rev-root review_message_id");
    let (st, _) = support::action(
        addr1,
        "send_message",
        Some("me"),
        json!({"threadId":"rev-root-thr","verdict":{"decision":"approve","resolvesMessageId":ship_id}}),
    )
    .await;
    assert_eq!(st, 200);
    assert_eq!(
        db.read()
            .await
            .query_one(
                "SELECT state='done' AND review_message_id IS NULL FROM tasks WHERE id='rev-root'",
                &[]
            )
            .await
            .unwrap()
            .get::<_, bool>(0),
        true
    );

    // 4. Card for done task + approving it leaves task done and triggers zero task changes or WS frames.
    let mut ws_done = ws_connect(addr1, "me", &["task:done-task"]).await;
    let before_done_changes: i64 = db
        .read()
        .await
        .query_one(
            "SELECT count(*) FROM changes WHERE object='task' AND object_id='done-task'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    let (st, done_card) = support::action(
        addr1,
        "send_message",
        Some("me"),
        json!({"threadId":"thr","review":{"title":"Late","reasoning":[],"taskId":"done-task"}}),
    )
    .await;
    assert_eq!(st, 200, "{done_card}");
    let (st, _) = support::action(
        addr1,
        "send_message",
        Some("other"),
        json!({"threadId":"thr","verdict":{"decision":"approve","resolvesMessageId":done_card["data"]["message"]["id"]}}),
    )
    .await;
    assert_eq!(st, 200);
    let after_done_changes: i64 = db
        .read()
        .await
        .query_one(
            "SELECT count(*) FROM changes WHERE object='task' AND object_id='done-task'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(after_done_changes, before_done_changes);
    // Drain thread.message updates on task:done-task (none should be task.changed).
    while let Ok(Some(Ok(tokio_tungstenite::tungstenite::Message::Text(txt)))) =
        tokio::time::timeout(
            std::time::Duration::from_millis(120),
            futures_util::StreamExt::next(&mut ws_done),
        )
        .await
    {
        assert!(
            !txt.contains("\"task.changed\""),
            "refused task edit leaked WS frame: {txt}"
        );
    }

    // 5. Multi-step edit where step 1 (withdraw on blocked-task) fails and step 2 (verdict on settle-ok) succeeds.
    let (st, blk_card) = support::action(
        addr1,
        "send_message",
        Some("me"),
        json!({"threadId":"thr","review":{"title":"Blk","reasoning":[],"taskId":"blocked-task"}}),
    )
    .await;
    assert_eq!(st, 200, "{blk_card}");
    let (st, ok_card) = support::action(
        addr1,
        "send_message",
        Some("other"),
        json!({"threadId":"thr","review":{"title":"Ok","reasoning":[],"taskId":"settle-ok"}}),
    )
    .await;
    assert_eq!(st, 200, "{ok_card}");
    let (st, edit_both) = support::action(
        addr1,
        "send_message",
        Some("me"),
        json!({"threadId":"thr","messageId":blk_card["data"]["message"]["id"],"verdict":{"decision":"approve","resolvesMessageId":ok_card["data"]["message"]["id"]}}),
    )
    .await;
    assert_eq!(st, 200, "{edit_both}");
    assert_eq!(
        db.read()
            .await
            .query_one("SELECT state FROM tasks WHERE id='blocked-task'", &[])
            .await
            .unwrap()
            .get::<_, String>(0),
        "review"
    );
    assert_eq!(
        db.read()
            .await
            .query_one("SELECT state FROM tasks WHERE id='settle-ok'", &[])
            .await
            .unwrap()
            .get::<_, String>(0),
        "done"
    );

    // 6. Parallel races across 2 real connections over many rounds: verdicts, answers, identical clientKey repeats.
    for round in 0..20 {
        let (st, c) = support::action(
            addr1,
            "send_message",
            Some("bot"),
            json!({"threadId":"thr","review":{"title":format!("R{round}"),"reasoning":[]}}),
        )
        .await;
        assert_eq!(st, 200);
        let cid = c["data"]["message"]["id"].as_str().unwrap().to_owned();
        let (r1, r2) = tokio::join!(
            support::action(
                addr1,
                "send_message",
                Some("me"),
                json!({"threadId":"thr","verdict":{"decision":"approve","resolvesMessageId":cid}}),
            ),
            support::action(
                addr2,
                "send_message",
                Some("other"),
                json!({"threadId":"thr","verdict":{"decision":"reject","resolvesMessageId":cid,"note":"no"}}),
            ),
        );
        let mut codes = [r1.0, r2.0];
        codes.sort();
        assert_eq!(codes, [200, 422], "verdict round {round}: {r1:?} {r2:?}");
        let loser = if r1.0 == 422 { &r1.1 } else { &r2.1 };
        assert_eq!(loser["problems"][0]["code"], "verdict_race");

        let (st, q) = support::action(
            addr1,
            "send_message",
            Some("bot"),
            json!({"threadId":"thr","questionnaire":{"title":format!("Q{round}"),"question":"?","options":["A","B"]}}),
        )
        .await;
        assert_eq!(st, 200);
        let qid = q["data"]["message"]["id"].as_str().unwrap().to_owned();
        let (a1, a2) = tokio::join!(
            support::action(
                addr1,
                "send_message",
                Some("me"),
                json!({"threadId":"thr","answer":{"resolvesMessageId":qid,"option":"A"}}),
            ),
            support::action(
                addr2,
                "send_message",
                Some("other"),
                json!({"threadId":"thr","answer":{"resolvesMessageId":qid,"option":"B"}}),
            ),
        );
        let mut codes = [a1.0, a2.0];
        codes.sort();
        assert_eq!(codes, [200, 422], "answer round {round}: {a1:?} {a2:?}");
        let loser = if a1.0 == 422 { &a1.1 } else { &a2.1 };
        assert_eq!(loser["problems"][0]["code"], "verdict_race");
    }
    for round in 0..10 {
        let body = json!({"threadId":"thr","text":"@Bot parallel","clientKey":format!("par-key-{round:02}")});
        let (a, b) = tokio::join!(
            support::action(addr1, "send_message", Some("me"), body.clone()),
            support::action(addr2, "send_message", Some("me"), body),
        );
        assert_eq!(a.0, 200, "{a:?}");
        assert_eq!(b.0, 200, "{b:?}");
        assert_eq!(a.1["data"]["message"]["id"], b.1["data"]["message"]["id"]);
    }

    // 7. Lost DB connection during a follow-on task step in send_message returns 500, never 200.
    let (st, lost_card) = support::action(
        addr1,
        "send_message",
        Some("me"),
        json!({"threadId":"thr","review":{"title":"Lost","reasoning":[],"taskId":"lost-task"}}),
    )
    .await;
    assert_eq!(st, 200, "{lost_card}");
    let db_drop = std::sync::Arc::new(tokio::sync::RwLock::new(connect().await));
    let app_drop =
        hyperidle_server::router(hyperidle_server::Inbox::new(db_drop), "deployment", "1").unwrap();
    let l_drop = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr_drop = l_drop.local_addr().unwrap();
    let srv_drop = tokio::spawn(async move { axum::serve(l_drop, app_drop).await.unwrap() });

    db.read()
        .await
        .batch_execute(
            "CREATE FUNCTION kill_on_lost_task() RETURNS trigger AS $$
             BEGIN
               IF NEW.id = 'lost-task' AND NEW.state = 'done' THEN
                 PERFORM pg_terminate_backend(pg_backend_pid());
               END IF;
               RETURN NEW;
             END;
             $$ LANGUAGE plpgsql;
             CREATE TRIGGER trg_kill_lost_task BEFORE UPDATE ON tasks
             FOR EACH ROW EXECUTE FUNCTION kill_on_lost_task();",
        )
        .await
        .unwrap();
    let (st, lost_res) = support::action(
        addr_drop,
        "send_message",
        Some("other"),
        json!({"threadId":"thr","verdict":{"decision":"approve","resolvesMessageId":lost_card["data"]["message"]["id"]}}),
    )
    .await;
    assert_eq!(
        st, 500,
        "lost DB connection must error, never save: {lost_res}"
    );
    assert_eq!(
        db.read()
            .await
            .query_one("SELECT state FROM tasks WHERE id='lost-task'", &[])
            .await
            .unwrap()
            .get::<_, String>(0),
        "review"
    );
    assert!(
        db.read()
            .await
            .query_one(
                "SELECT resolved_at FROM messages WHERE id=$1",
                &[&lost_card["data"]["message"]["id"].as_str().unwrap()],
            )
            .await
            .unwrap()
            .get::<_, Option<String>>(0)
            .is_none(),
        "lost DB connection must roll back the message too"
    );

    srv_drop.abort();
    srv2.abort();
    srv1.abort();
}
