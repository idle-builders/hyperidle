use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};
use tokio_tungstenite::{connect_async, tungstenite::Message};

#[tokio::test]
#[ignore = "requires disposable PostgreSQL"]
async fn only_one_stop_notification() {
    let cfg = std::env::var("HYPERIDLE_TEST_PG").unwrap();
    let ((db, driver), (runner, rdriver)) = tokio::try_join!(
        tokio_postgres::connect(&cfg, tokio_postgres::NoTls),
        tokio_postgres::connect(&cfg, tokio_postgres::NoTls),
    )
    .unwrap();
    tokio::spawn(driver);
    tokio::spawn(rdriver);
    let q = "select 'stop_http_' || replace(gen_random_uuid()::text, '-', '')";
    let schema: String = db.query_one(q, &[]).await.unwrap().get(0);
    let search_path = format!("set search_path = {schema}");
    db.batch_execute(&format!(
        "create schema {schema}; {search_path};
         create table users(id text primary key,owner_user_id text,kind text not null,key_hash text);
         insert into users values ('agent','owner','ai',null),('other','owner','ai',null),('owner',null,'human',null),('guest',null,'human',null),('peer',null,'human',null);
         update users set key_hash=encode(sha256(convert_to(id,'UTF8')),'hex');
         create table user_teams(user_id text not null,team_id text not null);
         insert into user_teams values('agent','t'),('peer','t');
         create table agent_sessions(id text primary key,agent_id text not null,state text not null);
         insert into agent_sessions values ('no-ws','agent','running'),('live','agent','running'),('ending','agent','running'),('fail','agent','running'),('ended','agent','ended'),('gone','guest','queued');
         create table inbox(id text primary key,user_id text not null,key text not null,object_id text,reason text not null,created_at text not null,read_at text,seen_at text,change_id text,follow_id text,check(object_id != 'fail'));
         create unique index inbox_user_key_uq on inbox(user_id,key);"
    ))
    .await
    .unwrap();
    runner.batch_execute(&search_path).await.unwrap();
    let db = std::sync::Arc::new(tokio::sync::RwLock::new(db));
    let app =
        hyperidle_server::router(hyperidle_server::Inbox::new(db.clone()), "deploy", "1").unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let raw = async |method: &str, url: &str, key: Option<&str>, body: &str| {
        let mut s = TcpStream::connect(addr).await.unwrap();
        let auth = key.map_or(String::new(), |k| format!("X-API-Key: {k}\r\n"));
        let ct = if body.is_empty() {
            ""
        } else {
            "Content-Type: application/json\r\n"
        };
        let req = format!(
            "{method} /api/{url} HTTP/1.1\r\nHost: localhost\r\n{auth}{ct}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        s.write_all(req.as_bytes()).await.unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).await.unwrap();
        let (head, payload) = out.split_once("\r\n\r\n").unwrap();
        let status = head.split_whitespace().nth(1).unwrap().parse().unwrap();
        (status, serde_json::from_str::<Value>(payload).unwrap())
    };
    let path = "actions/stop_session";
    let post = async |key: &str, url: &str, input: Value| {
        raw("POST", url, Some(key), &input.to_string()).await
    };
    let ok = (200, json!({"ok":true,"data":null}));

    // No live agents subscribed: stop still succeeds and persists the inbox row.
    let no_ws = post("owner", path, json!({"id":"no-ws"})).await;
    let checks = [
        raw("POST", path, None, r#"{"id":"live"}"#).await.0,
        raw("GET", path, Some("owner"), "").await.0,
        post("owner", path, json!({})).await.0,
        post("owner", path, json!({"id":123})).await.0,
        post("owner", path, json!({"id":"live","extra":1})).await.0,
        post("deploy", path, json!({})).await.0,
        raw("POST", path, Some("owner"), "{bad").await.0,
        post("deploy", path, json!({"id":"live"})).await.0,
    ];
    let mut probs = Vec::new();
    for id in ["live", "gone", "missing"] {
        let (st, out) = post("guest", path, json!({"id":id})).await;
        let p = &out["problems"][0];
        probs.push((st, p["code"].to_string(), p["message"].to_string()));
    }
    let ended_res = post("guest", path, json!({"id":"ended"})).await;

    macro_rules! recv {
        ($ws:expr) => {{
            let msg = tokio::time::timeout(std::time::Duration::from_secs(3), $ws.next())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            serde_json::from_str::<Value>(msg.to_text().unwrap()).unwrap()
        }};
    }
    let open_ws = async |user: &str| {
        let tok = post(user, "auth/ws-token", json!({})).await.1;
        let url = format!(
            "ws://{addr}/api/ws?token={}",
            tok["token"].as_str().unwrap()
        );
        let (mut ws, _) = connect_async(url).await.unwrap();
        let sub =
            Message::text(json!({"type":"subscribe","topic":format!("user:{user}")}).to_string());
        assert_eq!(recv!(ws)["type"], "connected");
        ws.send(sub.clone()).await.unwrap();
        assert_eq!(recv!(ws)["type"], "subscribed");
        (ws, sub)
    };
    let (mut ws, subscribe) = open_ws("agent").await;
    let (mut other_ws, other_sub) = open_ws("other").await;

    // Independent tx ending session commits while HTTP stop waits -> 200, no row, no nudge.
    runner
        .batch_execute("begin; update agent_sessions set state='ended' where id='ending';")
        .await
        .unwrap();
    let (mut race_blocked, race_fut) = (false, post("owner", path, json!({"id":"ending"})));
    tokio::pin!(race_fut);
    tokio::select! {
        _ = &mut race_fut => {}
        _ = tokio::time::sleep(std::time::Duration::from_millis(50)) => { race_blocked = true; }
    }
    runner.batch_execute("commit").await.unwrap();
    let race_res = race_fut.await;
    // Failed insert (CHECK violation) -> 500 and no WS nudge.
    let fail_res = post("owner", path, json!({"id":"fail"})).await;
    // Concurrent + sequential duplicates produce one inbox row and one WS nudge to agent only.
    let (a, b) = tokio::join!(
        post("owner", path, json!({"id":"live"})),
        post("peer", path, json!({"id":"live"}))
    );
    let dup = post("owner", path, json!({"id":"live"})).await;
    let update = recv!(ws);
    let q_id = "select id from inbox where user_id='agent' and reason='stop' and key='stop-session:live' and object_id='live' and read_at is null";
    let id: String = db.read().await.query_one(q_id, &[]).await.unwrap().get(0);
    ws.send(subscribe).await.unwrap();
    let agent_barrier = recv!(ws);
    other_ws.send(other_sub).await.unwrap();
    let other_barrier = recv!(other_ws);
    let rows = db
        .read()
        .await
        .query("select key from inbox order by key", &[])
        .await
        .unwrap();
    let keys: Vec<String> = rows.iter().map(|r| r.get(0)).collect();
    let drop_sql = format!("drop schema if exists {schema} cascade");
    db.read().await.batch_execute(&drop_sql).await.unwrap();
    server.abort();

    for res in [no_ws, ended_res, race_res, a, b, dup] {
        assert_eq!(res, ok);
    }
    assert_eq!(checks, [401, 404, 400, 400, 400, 400, 500, 403]);
    assert_eq!(
        probs[0],
        (
            422,
            "\"forbidden\"".into(),
            "\"Only the agent's owner or a team member may stop it.\"".into()
        )
    );
    assert_eq!(
        probs[1],
        (422, "\"not_found\"".into(), "\"Agent not found.\"".into())
    );
    assert_eq!(
        probs[2],
        (422, "\"not_found\"".into(), "\"Session not found.\"".into())
    );
    assert!(race_blocked);
    assert_eq!(
        fail_res,
        (
            500,
            json!({"error":"Internal server error","code":"INTERNAL_ERROR"})
        )
    );
    assert_eq!(
        update,
        json!({"topic":"user:agent","type":"update","kind":"inbox","data":{"id":id}})
    );
    assert_eq!(
        (&agent_barrier["type"], &other_barrier["type"]),
        (&json!("subscribed"), &json!("subscribed"))
    );
    assert_eq!(keys, ["stop-session:live", "stop-session:no-ws"]);
}
