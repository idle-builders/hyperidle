use serde_json::{Value, json};
use std::net::SocketAddr;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

async fn raw(addr: SocketAddr, method: &str, headers: &[(&str, &str)], body: &str) -> (u16, Value) {
    let mut socket = TcpStream::connect(addr).await.unwrap();
    let mut req = format!("{method} /api/actions/open_user HTTP/1.1\r\nHost: localhost\r\n");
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
async fn profile_visibility() {
    let (db, conn) = hyperidle_pg::connect(&std::env::var("HYPERIDLE_TEST_PG").unwrap())
        .await
        .unwrap();
    tokio::spawn(conn);
    db.batch_execute("set search_path=pg_temp;create temp table users(id text,key_hash text,kind text,name text,role text,status text,avatar_url text,created_at text,agent_category text,owner_user_id text,health text,discipline text,what text,run boolean,program text);
 create temp table user_teams(team_id text,user_id text,is_default_runner bool);
 create temp table teams(id text,name text,is_global bool,created_at text);
 create temp table org_edges(id text,from_user_id text,mechanism text,target text,created_at text);
 create temp table presence(copy text,user_id text,runner bool,until timestamptz,primary key(copy,user_id));
 insert into users(id,key_hash,kind,name,role,status,created_at,run) values('a',encode(sha256('agent'),'hex'),'ai','zoe','writer','active','2025',false),('b',null,'human','Émile','person','active','2025',false),('c',null,'ai','Adam','writer','active','2025',true),('d',null,'ai','System','system','active','2025',false);
 update users set owner_user_id='a' where id='c';").await.unwrap();
    db.batch_execute("create temp table follows(id text,user_id text,event text,object_id text,paused bool);
 insert into follows values('f','a','followed.changed','x',false),('fb','b','mention.of_me',null,true);
 create temp table documents(id text,slot text,status text,parent_kind text,parent_id text,scope_kind text,scope_id text,position int,title text);
 insert into documents select 'stranger-'||n,'ordinary','active','agent','a','user','stranger',-1,'S' from generate_series(1,200) n;
 insert into documents values ('skill','skill','active','agent','a','user','a',2,'Z'),('about','agent_file','active','agent','a','user','a',1,'X'),('rule','rule','active','agent','a','user','a',2,'A'),('prompt','prompt','active','agent','a','user','a',1,'P'),('gone','rule','archived','agent','a','user','a',0,'Y'),('private','ordinary','active','agent','a','user','a',3,'B'),('human-about','agent_file','active','agent','b','user','b',1,'H'),('human-skill','skill','active','agent','b','user','b',4,'A'),('human-rule','rule','active','agent','b','user','b',5,'R');
 create temp table threads(id text,host_kind text,participants text,host_id text,deleted_at text);
 insert into threads values('t-priv','user','[\"b\"]','b',null),('t-team','team','[]','team',null);
 create temp table inbox(id text,user_id text,reason text,change_id text,follow_id text,object_id text,created_at text,read_at text,seen_at text);
 insert into inbox(id,user_id,reason,change_id,created_at) values('z','a','task_stop',null,'2025'),('y','a','message','c-team','2026'),('h','a','message','c-priv','2028'),('m','a','message','c-missing','2029'),('x','b','message',null,'2027');
 create temp table changes(id text,object text,object_id text,kind text,actor text,before text,after text,at text);
 insert into changes values('c-priv','thread','t-priv','message','b',null,'bad json','2028'),('c-team','thread','t-team','message','b',null,'{\"ok\":1}','2026');").await.unwrap();
    let app = hyperidle_server::router(
        hyperidle_server::Inbox::new(std::sync::Arc::new(tokio::sync::RwLock::new(db))),
        "deploy",
        "1",
    )
    .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(hyperidle_server::serve(listener, app));
    let (status, view) = raw(addr, "POST", &[("X-API-Key", "deploy")], "").await;
    assert_eq!(status, 200, "{view}");
    assert_eq!(
        view,
        json!({"ok":true,"data":{"user":null,"inbox":null,"documentIds":[],"follows":[]}})
    );
    let (status, dep_other) = search(addr, "deploy", json!({"id":"b"})).await;
    assert_eq!(status, 200, "{dep_other}");
    assert_eq!(dep_other["data"]["user"]["id"], "b");
    assert!(dep_other["data"]["inbox"].is_null());
    assert_eq!(
        dep_other["data"]["follows"],
        json!([{"id":"fb","event":"mention.of_me","objectId":null,"paused":true}])
    );
    assert_eq!(
        search(addr, "deploy", json!({"id":"absent"})).await,
        (
            422,
            json!({"ok":false,"problems":[{"code":"not_found","message":"No user with id 'absent'.","path":"id"}]})
        )
    );
    let (_, other) = search(addr, "agent", json!({"id":"b","unread":true})).await;
    assert_eq!(other["data"]["user"]["id"], "b");
    assert_eq!(
        other["data"]["documentIds"],
        json!([{"id":"human-about","slot":"agent_file"}])
    );
    assert!(other["data"]["inbox"].is_null());
    for special in ["c", "d"] {
        let (code, body) = search(addr, "agent", json!({"id":special})).await;
        assert_eq!(code, 200, "{body}");
        assert_eq!(body["data"]["user"]["id"], special);
        assert!(body["data"]["inbox"].is_null());
    }
    let (_, own) = search(addr, "agent", json!({})).await;
    assert_eq!(own["data"]["inbox"].as_array().unwrap().len(), 2);
    assert_eq!(own["data"]["inbox"][0]["id"], "y");
    assert_eq!(own["data"]["inbox"][0]["change"]["after"], json!({"ok":1}));
    assert_eq!(own["data"]["inbox"][1]["id"], "z");
    assert_eq!(
        own["data"]["documentIds"],
        json!([{"id":"about","slot":"agent_file"},{"id":"rule","slot":"rule"},{"id":"skill","slot":"skill"}])
    );
    assert_eq!(own["data"]["follows"][0]["id"], "f");
    let (_, unread) = search(addr, "agent", json!({"id":"a","unread":true})).await;
    assert_eq!(unread["data"]["inbox"][0]["id"], "z");
    assert_eq!(unread["data"]["inbox"][1]["id"], "y");
    assert_eq!(search(addr, "agent", json!({"id":"absent"})).await.0, 422);
    assert_eq!(search(addr, "wrong", json!({})).await.0, 401);
    assert_eq!(raw(addr, "GET", &[("X-API-Key", "agent")], "").await.0, 404);
    for bad in [json!({"id":""}), json!({"unread":null}), json!({"extra":1})] {
        assert_eq!(search(addr, "agent", bad).await.0, 400);
    }
    server.abort();
}
