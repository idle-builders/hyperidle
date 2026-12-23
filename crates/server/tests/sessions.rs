use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};
#[tokio::test]
#[ignore = "requires disposable PostgreSQL"]
async fn sessions_only_visible_before_limit() {
    let (db, driver) = tokio_postgres::connect(
        &std::env::var("HYPERIDLE_TEST_PG").unwrap(),
        tokio_postgres::NoTls,
    )
    .await
    .unwrap();
    tokio::spawn(driver);
    db.batch_execute(r#"create temp table users(id text,key_hash text,owner_user_id text);
 insert into users values('me',encode(sha256('person'),'hex'),null),('mine',null,'me');
 create temp table documents(id text,parent_kind text,scope_kind text,scope_id text,slot text);
 insert into documents values ('doc_self',null,'user','me','ordinary'),('doc',null,'user','mine','ordinary'),('private',null,'user','other','ordinary'),('null_scope',null,'user',null,'ordinary'),('artifact','task','user','other','ordinary'),('skill_doc',null,'user','other','skill'),('team_doc',null,'team','t','ordinary');
 create temp table threads(id text,host_kind text,host_id text,participants text,deleted_at text);
 insert into threads values ('direct','user','u','["me"]',null),('denied','user','u','["other"]',null),('bad','user','u','["me",1]',null),('empty_member','user','u','["me",""]',null),('malformed','user','u','not-json',null),('agent_ok','agent','a','["me"]',null),('agent_no','agent','a','["other"]',null),('team','team','t','[]',null),('factory','factory','f','[]',null),('deleted','team','t','[]','2025'),('self_doc','document','doc_self','[]',null),('owned','document','doc','[]',null),('hidden','document','private','["me"]',null),('null_doc','document','null_scope','[]',null),('task_doc','document','artifact','[]',null),('slot_doc','document','skill_doc','[]',null),('shared_doc','document','team_doc','[]',null),('missing_doc','document','nope','[]',null);
 create temp table agent_sessions(id text,thread_id text,agent_id text,task_id text,state text,outcome text,attempt integer,failure_reason text,handover_notes text,queued_at text,started_at text,ended_at text);
 set search_path = pg_temp;
 insert into agent_sessions(id,thread_id,agent_id,state,attempt,queued_at)
 select id,id,'a','running',1,'2025' from threads;
 insert into agent_sessions(id,thread_id,agent_id,state,attempt,queued_at)
 select 'x'||i,'denied','a','running',1,'2026' from generate_series(1,55)i;
 insert into agent_sessions(id,agent_id,state,attempt,queued_at) values('solo','b','queued',1,null);"#).await.unwrap();
    let app = hyperidle_server::router(
        hyperidle_server::Inbox::new(std::sync::Arc::new(tokio::sync::RwLock::new(db))),
        "deployment",
        "1",
    )
    .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let call_raw = async |key: Option<&str>, raw_body: &str| {
        let mut s = TcpStream::connect(addr).await.unwrap();
        let auth = key
            .map(|k| format!("X-API-Key: {k}\r\n"))
            .unwrap_or_default();
        let req = format!(
            "POST /api/actions/search_sessions HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{auth}Connection: close\r\n\r\n{raw_body}",
            raw_body.len()
        );
        s.write_all(req.as_bytes()).await.unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).await.unwrap();
        let (head, body) = out.split_once("\r\n\r\n").unwrap();
        (
            head.split_whitespace()
                .nth(1)
                .unwrap()
                .parse::<u16>()
                .unwrap(),
            serde_json::from_str::<Value>(body).unwrap(),
        )
    };
    let call = async |input: Value| call_raw(Some("person"), &input.to_string()).await;
    let ids = |out: &Value| {
        out["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["id"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let (status, out) = call(json!({"limit":100})).await;
    assert_eq!(status, 200, "{out}");
    assert_eq!(
        ids(&out),
        [
            "team",
            "task_doc",
            "slot_doc",
            "shared_doc",
            "self_doc",
            "owned",
            "factory",
            "direct",
            "agent_ok",
            "solo",
        ]
    );
    let (status, limited) = call(json!({"limit":4})).await;
    assert_eq!(status, 200);
    assert_eq!(
        ids(&limited),
        ["team", "task_doc", "slot_doc", "shared_doc"]
    );
    assert_eq!(
        call(json!({"threadId":"hidden"})).await.1["data"],
        json!([])
    );
    assert_eq!(ids(&call(json!({"threadId":"team"})).await.1), ["team"]);
    for empty in [
        json!({"taskId":""}),
        json!({"threadId":""}),
        json!({"agentId":""}),
    ] {
        let (st, res) = call(empty).await;
        assert_eq!((st, res["data"].clone()), (200, json!([])));
    }
    assert_eq!(call_raw(None, "{}").await.0, 401);
    let (st, nobody) = call_raw(Some("deployment"), "{}").await;
    assert_eq!(
        (st, nobody["problems"][0]["code"].as_str()),
        (403, Some("no_person"))
    );
    let (st, bad_nobody) = call_raw(Some("deployment"), r#"{"limit":0}"#).await;
    assert_eq!(
        (st, bad_nobody["code"].as_str()),
        (400, Some("VALIDATION_ERROR"))
    );
    let (st, bad_json) = call_raw(Some("person"), "{").await;
    assert_eq!(
        (st, bad_json["code"].as_str()),
        (400, Some("VALIDATION_ERROR"))
    );
    for (input, code) in [
        (json!({"state":"done"}), "invalid_value"),
        (json!({"agentId":null}), "invalid_type"),
        (json!({"withHandoverNotes":1}), "invalid_type"),
        (json!({"limit":101}), "too_big"),
        (json!({"limit":1.5}), "invalid_type"),
        (json!({"limit":0}), "too_small"),
        (json!({"userId":"u"}), "unrecognized_keys"),
        (json!([]), "invalid_type"),
    ] {
        let (st, err) = call(input).await;
        assert_eq!(st, 400);
        assert_eq!(err["code"], "VALIDATION_ERROR");
        assert_eq!(err["details"]["issues"][0]["code"], code);
    }
    assert_eq!(
        call(json!({"limit":1.5})).await.1["details"]["issues"][0]["format"],
        "safeint"
    );
    server.abort();
}
