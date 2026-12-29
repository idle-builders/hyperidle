use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};
use tokio_tungstenite::{connect_async, tungstenite::Message};

async fn http(
    addr: std::net::SocketAddr,
    path: &str,
    key: Option<&str>,
    body: &str,
) -> (u16, Value) {
    let mut stream = TcpStream::connect(addr).await.unwrap();
    let auth = key
        .map(|k| format!("X-API-Key: {k}\r\n"))
        .unwrap_or_default();
    let req = format!(
        "POST {path} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{auth}Connection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(req.as_bytes()).await.unwrap();
    let mut out = String::new();
    stream.read_to_string(&mut out).await.unwrap();
    let (head, body) = out.split_once("\r\n\r\n").unwrap();
    (
        head.split_whitespace().nth(1).unwrap().parse().unwrap(),
        serde_json::from_str(body).unwrap(),
    )
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL"]
async fn apply_once() {
    let (db, conn) = tokio_postgres::connect(
        &std::env::var("HYPERIDLE_TEST_PG").unwrap(),
        tokio_postgres::NoTls,
    )
    .await
    .unwrap();
    tokio::spawn(conn);
    db.batch_execute("create temp table users(id text, key_hash text, owner_user_id text);
 insert into users values('bot',encode(sha256('bot'),'hex'),null),('other',encode(sha256('other'),'hex'),null);
 create temp table documents(id text,parent_kind text,scope_kind text,scope_id text,slot text);
 create temp table threads(id text,host_kind text,host_id text,participants text,deleted_at text);
 insert into threads values('th','team','tm','[]',null);
 create temp table tasks(id text,state text,updated_at text,tokens_actual_json text);
 insert into tasks values('t','accepted','0',null),('t2','accepted','0',null);
 create temp table task_dispatch_attempts(task_id text,agent_id text,status text,updated_at text);
 insert into task_dispatch_attempts values('t','bot','requested','0');
 create temp table agent_sessions(id text primary key,agent_id text,task_id text,thread_id text,state text,outcome text,attempt int default 1,failure_reason text,handover_notes text,queued_at text,started_at text,ended_at text,received_report_ids text[] not null default '{}');
 set search_path = pg_temp, pg_catalog;").await.unwrap();
    let db = std::sync::Arc::new(tokio::sync::RwLock::new(db));
    let app =
        hyperidle_server::router(hyperidle_server::Inbox::new(db.clone()), "deploy", "1").unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let call = async |actor: &str, input: &Value| {
        http(
            addr,
            "/api/actions/edit_session",
            Some(actor),
            &input.to_string(),
        )
        .await
    };

    // The body starts arriving after authentication. Reassign before the write.
    let mut slow = TcpStream::connect(addr).await.unwrap();
    let body = r#"{"id":"late","state":"running"}"#;
    slow.write_all(format!("POST /api/actions/edit_session HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nX-API-Key: other\r\nExpect: 100-continue\r\nConnection: close\r\n\r\n",body.len()).as_bytes()).await.unwrap();
    let mut ready = [0; 25];
    tokio::time::timeout(
        std::time::Duration::from_secs(3),
        slow.read_exact(&mut ready),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(&ready, b"HTTP/1.1 100 Continue\r\n\r\n");
    db.write()
        .await
        .execute("UPDATE users SET key_hash=NULL WHERE id='other'", &[])
        .await
        .unwrap();
    slow.write_all(body.as_bytes()).await.unwrap();
    let mut response = String::new();
    slow.read_to_string(&mut response).await.unwrap();
    assert!(response.starts_with("HTTP/1.1 401"), "{response}");
    assert!(
        db.read()
            .await
            .query_opt("SELECT FROM agent_sessions WHERE id='late'", &[])
            .await
            .unwrap()
            .is_none()
    );
    db.write()
        .await
        .execute(
            "UPDATE users SET key_hash=encode(sha256('other'),'hex') WHERE id='other'",
            &[],
        )
        .await
        .unwrap();

    // Subscribe over WS to sessions:running, task:t, task:t2, thread:th, and user:bot.
    let (st, tok) = http(addr, "/api/auth/ws-token", Some("bot"), "{}").await;
    assert_eq!(st, 200);
    let (mut ws, _) = connect_async(format!(
        "ws://{addr}/api/ws?token={}",
        tok["token"].as_str().unwrap()
    ))
    .await
    .unwrap();
    let next_ws = async |ws: &mut tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<TcpStream>,
    >|
           -> Value {
        let msg = tokio::time::timeout(std::time::Duration::from_secs(2), ws.next())
            .await
            .expect("ws frame")
            .unwrap()
            .unwrap();
        serde_json::from_str(msg.to_text().unwrap()).unwrap()
    };
    assert_eq!(next_ws(&mut ws).await, json!({"type":"connected"}));
    for topic in [
        "sessions:running",
        "task:t",
        "task:t2",
        "thread:th",
        "user:bot",
    ] {
        ws.send(Message::Text(
            json!({"type":"subscribe","topic":topic}).to_string().into(),
        ))
        .await
        .unwrap();
        assert_eq!(
            next_ws(&mut ws).await,
            json!({"type":"subscribed","topic":topic})
        );
    }

    // Failed insert rolls back completely (no row, no WS nudge) and retry with same reportId succeeds.
    let bad_new = json!({"id":"rb","taskId":"t","threadId":"th","state":"running","reportId":"70000000-0000-4000-8000-000000000099","tokensJson":"bad-json"});
    assert_eq!(call("bot", &bad_new).await.0, 500);
    let rb_count: i64 = db
        .read()
        .await
        .query_one("select count(*) from agent_sessions where id='rb'", &[])
        .await
        .unwrap()
        .get(0);
    assert_eq!(rb_count, 0);

    let mut input = json!({"id":"s","taskId":"t","threadId":"th","state":"running","reportId":"70000000-0000-4000-8000-000000000001","tokensJson":"{\"fast\":4}"});
    let (a, b) = tokio::join!(call("bot", &input), call("bot", &input));
    assert_eq!(a.0, 200, "{a:?}");
    assert_eq!(a, b);
    assert_eq!(a.1["data"]["agentId"], "bot");
    assert!(a.1["data"].get("receivedReportIds").is_none());
    // Exactly one committed broadcast batch (never user:bot, never from rolled-back or duplicate call).
    for topic in ["sessions:running", "task:t", "thread:th"] {
        assert_eq!(
            next_ws(&mut ws).await,
            json!({"type":"update","topic":topic})
        );
    }
    let check = async |s_state: &str,
                       ended: bool,
                       t_state: &str,
                       attempt: &str,
                       usage: i64,
                       receipts: i32| {
        let row=db.read().await.query_one("select s.state,s.ended_at is not null,t.state,a.status,(t.tokens_actual_json::jsonb->>'fast')::bigint,cardinality(s.received_report_ids) from tasks t,task_dispatch_attempts a,agent_sessions s where t.id='t' and s.id='s'",&[]).await.unwrap();
        assert_eq!(
            (
                row.get::<_, &str>(0),
                row.get::<_, bool>(1),
                row.get::<_, &str>(2),
                row.get::<_, &str>(3),
                row.get::<_, i64>(4),
                row.get::<_, i32>(5)
            ),
            (s_state, ended, t_state, attempt, usage, receipts)
        );
    };
    check("running", false, "in_progress", "running", 4, 1).await;

    // Non-owner gets exact 422 forbidden problem and does not mutate or notify.
    let (st, forb) = call("other", &input).await;
    assert_eq!(
        (st, forb),
        (
            422,
            json!({"ok":false,"problems":[{"code":"forbidden","message":"You may only manage your own sessions."}]})
        )
    );
    // Rollback on update keeps session running with no ended_at or receipt, and emits no WS update.
    input["reportId"] = json!("70000000-0000-4000-8000-000000000002");
    input["state"] = json!("ended");
    input["outcome"] = json!("failed");
    input["attempt"] = json!(2);
    input["failureReason"] = json!("boom");
    input["handoverNotes"] = json!("saved");
    input["tokensJson"] = json!("bad-json");
    assert_eq!(call("bot", &input).await.0, 500);
    check("running", false, "in_progress", "running", 4, 1).await;

    input["tokensJson"] = json!("{\"fast\":3}");
    let end = call("bot", &input).await;
    assert_eq!(end.1["data"]["state"], "ended");
    assert_eq!(end.1["data"]["outcome"], "failed");
    assert_eq!(end.1["data"]["attempt"], 2);
    check("ended", true, "in_progress", "failed", 7, 2).await;
    for topic in ["sessions:running", "task:t", "thread:th"] {
        assert_eq!(
            next_ws(&mut ws).await,
            json!({"type":"update","topic":topic})
        );
    }

    // Second ended (new reportId) and non-owner on ended session do not apply or notify.
    input["reportId"] = json!("70000000-0000-4000-8000-000000000003");
    assert_eq!(call("bot", &input).await, end);
    assert_eq!(call("other", &input).await.0, 422);
    check("ended", true, "in_progress", "failed", 7, 2).await;

    // Late running report after ended preserves ended fields/attempt/task, merges tokens once, notifies once.
    let mut late = json!({"id":"s","taskId":"t","state":"running","outcome":"completed","attempt":9,"failureReason":"late","handoverNotes":"overwrite","reportId":"70000000-0000-4000-8000-000000000003","tokensJson":"{\"fast\":3}"});
    assert_eq!(call("bot", &late).await, end);
    check("ended", true, "in_progress", "failed", 10, 3).await;
    for topic in ["sessions:running", "task:t", "thread:th"] {
        assert_eq!(
            next_ws(&mut ws).await,
            json!({"type":"update","topic":topic})
        );
    }
    // Re-delivering the same late reportId is idempotent (no double tokens, no receipt, no WS).
    assert_eq!(call("bot", &late).await, end);
    check("ended", true, "in_progress", "failed", 10, 3).await;
    // Omitted reportId still applies late tokens without inserting NULL into received_report_ids.
    late.as_object_mut().unwrap().remove("reportId");
    assert_eq!(call("bot", &late).await, end);
    check("ended", true, "in_progress", "failed", 13, 3).await;
    for topic in ["sessions:running", "task:t", "thread:th"] {
        assert_eq!(
            next_ws(&mut ws).await,
            json!({"type":"update","topic":topic})
        );
    }
    // Two concurrent different reports of the same session add up tokens cleanly.
    let c1 = json!({"id":"s-conc","taskId":"t2","state":"queued","reportId":"70000000-0000-4000-8000-000000000011","tokensJson":"{\"fast\":10,\"in\":5}"});
    let c2 = json!({"id":"s-conc","taskId":"t2","state":"running","reportId":"70000000-0000-4000-8000-000000000012","tokensJson":"{\"fast\":25,\"out\":7}"});
    let (r1, r2) = tokio::join!(call("bot", &c1), call("bot", &c2));
    assert_eq!((r1.0, r2.0), (200, 200));
    let conc_tok: Value = serde_json::from_str(
        db.read()
            .await
            .query_one("SELECT tokens_actual_json FROM tasks WHERE id='t2'", &[])
            .await
            .unwrap()
            .get::<_, &str>(0),
    )
    .unwrap();
    assert_eq!(conc_tok, json!({"fast":35,"in":5,"out":7}));
    // Drain the 2 batches of nudges on t2 (sessions:running + task:t2 each).
    for _ in 0..4 {
        let _ = next_ws(&mut ws).await;
    }

    // Sentinel on t2 proves no stray frames (including user:bot) were queued from prior no-ops.
    assert_eq!(call("bot", &json!({"id":"s2","taskId":"t2","state":"queued","outcome":null,"reportId":"00000000-0000-0000-0000-000000000000"})).await.0, 200);
    for topic in ["sessions:running", "task:t2"] {
        assert_eq!(
            next_ws(&mut ws).await,
            json!({"type":"update","topic":topic})
        );
    }
    assert_eq!(call("bot", &json!({"id":"s3","taskId":"","threadId":"","state":"queued","reportId":"ffffffff-ffff-ffff-ffff-ffffffffffff"})).await.0, 200);
    assert_eq!(
        next_ws(&mut ws).await,
        json!({"type":"update","topic":"sessions:running"})
    );

    // Auth & Zod v4 validation parity.
    assert_eq!(
        http(
            addr,
            "/api/actions/edit_session",
            None,
            r#"{"id":"x","state":"queued"}"#
        )
        .await
        .0,
        401
    );
    let (st, nobody) = http(
        addr,
        "/api/actions/edit_session",
        Some("deploy"),
        r#"{"id":"x","state":"queued"}"#,
    )
    .await;
    assert_eq!(
        (st, nobody["problems"][0]["code"].as_str()),
        (403, Some("no_person"))
    );
    assert_eq!(
        http(addr, "/api/actions/edit_session", Some("deploy"), "{}")
            .await
            .0,
        400
    );
    for (bad, code) in [
        (
            json!({"id":"s","state":"queued","reportId":"invalid"}),
            "invalid_format",
        ),
        (
            json!({"id":"s","state":"queued","reportId":"FFFFFFFF-FFFF-FFFF-FFFF-FFFFFFFFFFFF"}),
            "invalid_format",
        ),
        (
            json!({"id":"s","state":"queued","reportId":null}),
            "invalid_type",
        ),
        (json!({"state":"queued"}), "invalid_type"),
        (json!({"id":"s","state":"bad"}), "invalid_value"),
        (
            json!({"id":"s","state":"queued","outcome":"bad"}),
            "invalid_value",
        ),
        (json!({"id":"s","state":"queued","attempt":0}), "too_small"),
        (
            json!({"id":"s","state":"queued","attempt":9007199254740992_i64}),
            "too_big",
        ),
        (
            json!({"id":"s","state":"queued","attempt":null}),
            "invalid_type",
        ),
        (
            json!({"id":"s","state":"queued","extra":1}),
            "unrecognized_keys",
        ),
        (json!([]), "invalid_type"),
    ] {
        let (st, err) = call("bot", &bad).await;
        assert_eq!(
            (
                st,
                err["code"].as_str(),
                err["details"]["issues"][0]["code"].as_str()
            ),
            (400, Some("VALIDATION_ERROR"), Some(code)),
            "{bad} -> {err}"
        );
    }
    // Too large for the column but a safe integer: the database refuses it.
    let large = json!({"id":"s","state":"queued","attempt":2147483648_i64});
    assert_eq!(call("bot", &large).await.0, 500);
    let (st, frac) = call("bot", &json!({"id":"s","state":"queued","attempt":1.5})).await;
    assert_eq!(
        (
            st,
            frac["details"]["issues"][0]["code"].as_str(),
            frac["details"]["issues"][0]["format"].as_str()
        ),
        (400, Some("invalid_type"), Some("safeint"))
    );
    // Negative fractional attempt yields only safeint invalid_type; huge negative integer yields both safeint and min(1).
    let (st, neg_frac) = call("bot", &json!({"id":"s","state":"queued","attempt":-1.5})).await;
    assert_eq!(
        (st, neg_frac["details"]["issues"].as_array().unwrap().len()),
        (400, 1)
    );
    assert_eq!(neg_frac["details"]["issues"][0]["format"], "safeint");
    let (st, huge_neg) = call(
        "bot",
        &json!({"id":"s","state":"queued","attempt":-9007199254740992_i64}),
    )
    .await;
    assert_eq!(st, 400);
    let issues = huge_neg["details"]["issues"].as_array().unwrap();
    assert_eq!(issues.len(), 2, "{huge_neg}");
    assert_eq!(
        (
            issues[0]["origin"].as_str(),
            issues[0]["code"].as_str(),
            issues[0]["minimum"].as_i64()
        ),
        (Some("int"), Some("too_small"), Some(-9007199254740991))
    );
    assert_eq!(
        (
            issues[1]["origin"].as_str(),
            issues[1]["code"].as_str(),
            issues[1]["minimum"].as_i64()
        ),
        (Some("number"), Some("too_small"), Some(1))
    );
    server.abort();
}
