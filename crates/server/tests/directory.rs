use serde_json::{Value, json};
use std::net::SocketAddr;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

async fn raw(addr: SocketAddr, method: &str, headers: &[(&str, &str)], body: &str) -> (u16, Value) {
    let mut socket = TcpStream::connect(addr).await.unwrap();
    let route = if body.is_empty() {
        "auth/ws-token"
    } else {
        "actions/search_users"
    };
    let mut req = format!("{method} /api/{route} HTTP/1.1\r\nHost: localhost\r\n");
    for (name, value) in headers {
        req.push_str(&format!("{name}: {value}\r\n"));
    }
    if !body.is_empty() {
        req.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    req.push_str("Connection: close\r\n\r\n");
    req.push_str(body);
    socket.write_all(req.as_bytes()).await.unwrap();
    let mut out = String::new();
    socket.read_to_string(&mut out).await.unwrap();
    let (head, payload) = out.split_once("\r\n\r\n").expect("HTTP response");
    (
        head.split_whitespace().nth(1).unwrap().parse().unwrap(),
        serde_json::from_str(payload)
            .unwrap_or_else(|err| panic!("non-JSON body ({head}): {err}: {payload:?}")),
    )
}

async fn search(addr: SocketAddr, key: &str, input: Value) -> (u16, Value) {
    let payload = input.to_string();
    raw(
        addr,
        "POST",
        &[("Content-Type", "application/json"), ("X-API-Key", key)],
        &payload,
    )
    .await
}
#[tokio::test]
#[ignore = "requires disposable PostgreSQL"]
async fn public_people() {
    let (db, conn) = tokio_postgres::connect(
        &std::env::var("HYPERIDLE_TEST_PG").unwrap(),
        tokio_postgres::NoTls,
    )
    .await
    .unwrap();
    tokio::spawn(conn);
    db.batch_execute("set search_path=pg_temp;create temp table users(id text,key_hash text,kind text,name text,role text,status text,avatar_url text,created_at text,agent_category text,owner_user_id text,health text,discipline text,what text,run boolean,program text);
 create temp table user_teams(team_id text,user_id text,is_default_runner bool);
 create temp table teams(id text,name text,is_global bool,created_at text);
 create temp table org_edges(id text,from_user_id text,mechanism text,target text,created_at text);
 insert into users(id,key_hash,kind,name,role,status,created_at,run) values('a',encode(sha256('agent'),'hex'),'ai','zoe','writer','active','2025',false),('b',null,'human','Émile','person','active','2025',false),('c',null,'ai','Adam','writer','active','2025',true),('d',null,'ai','System','system','active','2025',false);
 update users set owner_user_id='a' where id='c';").await.unwrap();
    let app = hyperidle_server::router(
        hyperidle_server::Inbox::new(std::sync::Arc::new(tokio::sync::RwLock::new(db))),
        "deploy",
        "1",
    )
    .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let (status, rows) = search(addr, "agent", json!({})).await;
    assert_eq!(status, 200, "{rows}");
    let ids = |v: &Value| {
        v["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["id"].clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(&rows), vec!["b", "a"]);
    assert_eq!(rows["data"][1]["hasKey"], true);
    assert!(!rows.to_string().contains("keyHash"));
    assert_eq!(
        ids(&search(addr, "agent", json!({"runs":true,"limit":1}))
            .await
            .1),
        vec!["c"]
    );
    assert_eq!(
        ids(&search(addr, "agent", json!({"ids":["c","d"]})).await.1),
        vec!["c", "d"]
    );
    for invalid in [
        json!({"ids":[null]}),
        json!({"kind":"bot"}),
        json!({"runs":1}),
        json!({"name":""}),
        json!({"limit":501}),
        json!({"oops":true}),
    ] {
        assert_eq!(search(addr, "agent", invalid).await.0, 400);
    }
    assert_eq!(search(addr, "deploy", json!({})).await.0, 403);
    assert_eq!(search(addr, "wrong", json!({})).await.0, 401);
    use futures_util::{SinkExt, StreamExt};
    let open = async |runner: bool| {
        let body = raw(addr, "POST", &[("X-API-Key", "agent")], "").await.1;
        let url = format!(
            "ws://{addr}/api/ws?token={}&runner={}",
            body["token"].as_str().unwrap(),
            u8::from(runner)
        );
        let (mut socket, _) = tokio_tungstenite::connect_async(url).await.unwrap();
        let hello = socket.next().await.unwrap().unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(hello.to_text().unwrap()).unwrap()["type"],
            "connected"
        );
        socket
    };
    let check = async |agent: bool, run: bool| {
        let result = search(addr, "agent", json!({"ids":["a","c"]})).await.1;
        let rows = result["data"].as_array().unwrap();
        assert_eq!(rows[0]["runnerConnected"], run);
        assert_eq!(rows[1]["runnerConnected"], agent);
    };
    check(false, false).await;
    let mut browser = open(false).await;
    check(true, false).await;
    browser
        .send(tokio_tungstenite::tungstenite::Message::text(
            r#"{"type":"subscribe","topic":"users"}"#,
        ))
        .await
        .unwrap();
    assert!(
        browser
            .next()
            .await
            .unwrap()
            .unwrap()
            .to_text()
            .unwrap()
            .contains("subscribed")
    );
    let mut runner = open(true).await;
    assert!(
        browser
            .next()
            .await
            .unwrap()
            .unwrap()
            .to_text()
            .unwrap()
            .contains("update")
    );
    check(true, true).await;
    runner.close(None).await.unwrap();
    assert!(
        browser
            .next()
            .await
            .unwrap()
            .unwrap()
            .to_text()
            .unwrap()
            .contains("update")
    );
    check(true, false).await;
    server.abort();
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL"]
async fn directory_filters_edges_teams_and_defects() {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message;
    let pg = std::env::var("HYPERIDLE_TEST_PG").unwrap();
    let (db, conn) = tokio_postgres::connect(&pg, tokio_postgres::NoTls)
        .await
        .unwrap();
    tokio::spawn(conn);
    db.batch_execute(
        "set search_path=pg_temp;
         create temp table users(id text,key_hash text,oidc_issuer text,oidc_subject text,kind text,name text,role text,status text,avatar_url text,created_at text,agent_category text,owner_user_id text,health text,discipline text,what text,run boolean,program text);
         create temp table teams(id text,name text,is_global bool,created_at text);
         create temp table user_teams(team_id text,user_id text,is_default_runner bool);
         create temp table org_edges(id text,from_user_id text,mechanism text,target text,created_at text);
         insert into users(id,key_hash,oidc_issuer,oidc_subject,kind,name,role,status,created_at,owner_user_id,discipline,run,program) values
           ('ada',encode(sha256('ada-key'),'hex'),'https://private.test','secret-ada','human','Ada 100%_Ready','founder','active','2025',null,'Design',false,null),
           ('bob',encode(sha256('bob-key'),'hex'),'https://private.test','secret-bob','human','Bob 100XXReady','member','idle','2025',null,'DESIGN',false,null),
           ('bot',null,null,null,'ai','Bot','agent','active','2025','ada','engineering',false,null),
           ('run1',null,null,null,'ai','Claude for Ada','agent','active','2025','ada',null,true,'claude');
         insert into teams values ('t2','Beta',false,'2025'),('t1','Global',true,'2025');
         insert into user_teams values ('t2','ada',true),('t1','ada',false),('t2','bot',false);
         insert into org_edges values ('e1','ada','discipline','design','2025'),('e2','ada','direct','bot','2025'),('e3','ada','team','t2','2025');",
    )
    .await
    .unwrap();
    let db = std::sync::Arc::new(tokio::sync::RwLock::new(db));
    let app =
        hyperidle_server::router(hyperidle_server::Inbox::new(db.clone()), "deploy", "1").unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let ids = |v: &Value| {
        v["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["id"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };

    // Privacy, ordered teams + defaultRunnerId, and case-insensitive discipline edge expansion.
    let (st, res) = search(addr, "ada-key", json!({"ids":["ada"]})).await;
    assert_eq!(st, 200);
    let body = res.to_string();
    assert!(
        !body.contains("private.test")
            && !body.contains("secret-ada")
            && !body.contains("key_hash")
    );
    assert_eq!(
        res["data"][0]["teams"],
        json!([{"id":"t1","name":"Global","isGlobal":true,"defaultRunnerId":null},{"id":"t2","name":"Beta","isGlobal":false,"defaultRunnerId":"ada"}])
    );
    let edges = res["data"][0]["edges"].as_array().unwrap();
    let mut resolved: Vec<_> = edges.iter().find(|e| e["id"] == "e1").unwrap()["resolvedUserIds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    resolved.sort();
    assert_eq!(resolved, vec!["ada", "bob"]);
    for id in ["e2", "e3"] {
        assert_eq!(
            edges.iter().find(|e| e["id"] == id).unwrap()["resolvedUserIds"],
            json!([])
        );
    }

    // Filters: literal LIKE chars, discipline, teamId keeps all teams, ids:[], kind/owner/status.
    for (q, want) in [
        (json!({"name":"%_ready"}), vec!["ada"]),
        (json!({"discipline":"dEsIgN"}), vec!["ada", "bob"]),
        (json!({"teamId":"t2"}), vec!["ada", "bot"]),
        (json!({"ids":[]}), vec![]),
        (json!({"kind":"ai","ownerUserId":"ada"}), vec!["bot"]),
        (json!({"status":"idle"}), vec!["bob"]),
    ] {
        let out = search(addr, "ada-key", q.clone()).await.1;
        assert_eq!(ids(&out), want);
        if q.get("teamId").is_some() {
            assert_eq!(out["data"][0]["teams"].as_array().unwrap().len(), 2);
        }
    }

    // Regression: float limit reports format="safeint".
    let (st, bad) = search(addr, "ada-key", json!({"limit":1.5})).await;
    assert_eq!(
        (st, bad["details"]["issues"][0]["format"].as_str()),
        (400, Some("safeint"))
    );

    // Presence: owner runner lights run1 only (not named bot); revocation clears before Close.
    let open = async |key: &str| {
        let tok = raw(addr, "POST", &[("X-API-Key", key)], "").await.1;
        let url = format!(
            "ws://{addr}/api/ws?token={}&runner=1",
            tok["token"].as_str().unwrap()
        );
        let (mut ws, _) = tokio_tungstenite::connect_async(url).await.unwrap();
        let _ = ws.next().await.unwrap().unwrap();
        ws
    };
    let _bob = open("bob-key").await;
    let mut ada_ws = open("ada-key").await;
    let live = search(addr, "ada-key", json!({"ids":["bot","run1"]}))
        .await
        .1;
    assert_eq!(
        (
            &live["data"][0]["runnerConnected"],
            &live["data"][1]["runnerConnected"]
        ),
        (&json!(false), &json!(true))
    );
    let q = "update users set key_hash=null where id='ada'";
    db.read().await.execute(q, &[]).await.unwrap();
    ada_ws
        .send(Message::text(r#"{"type":"subscribe","topic":"users"}"#))
        .await
        .unwrap();
    assert!(matches!(
        ada_ws.next().await,
        None | Some(Ok(Message::Close(_)))
    ));
    assert_eq!(
        search(addr, "bob-key", json!({"ids":["run1"]})).await.1["data"][0]["runnerConnected"],
        false
    );

    // Regression: NULL org_edges.mechanism returns 500 instead of panicking.
    let bad_edge = "insert into org_edges values ('bad','bob',null,'design','2025')";
    db.read().await.execute(bad_edge, &[]).await.unwrap();
    assert_eq!(
        search(addr, "bob-key", json!({"ids":["bob"]})).await,
        (
            500,
            json!({"error":"Internal server error","code":"INTERNAL_ERROR"})
        )
    );
    server.abort();
}
