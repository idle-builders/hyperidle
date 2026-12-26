use serde_json::{Value, json};
use std::net::SocketAddr;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

async fn raw(addr: SocketAddr, method: &str, headers: &[(&str, &str)], body: &str) -> (u16, Value) {
    let mut socket = TcpStream::connect(addr).await.unwrap();
    let mut req = format!("{method} /api/actions/search_workflows HTTP/1.1\r\nHost: localhost\r\n");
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

fn ids(out: &Value) -> Vec<&str> {
    out["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w["id"].as_str().unwrap())
        .collect()
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL"]
async fn workflow_search() {
    let (db, driver) = tokio_postgres::connect(
        &std::env::var("HYPERIDLE_TEST_PG").unwrap(),
        tokio_postgres::NoTls,
    )
    .await
    .unwrap();
    let driver = tokio::spawn(driver);
    db.batch_execute(
        "create temp table users(id text,key_hash text);
         insert into users values
           ('ada',encode(sha256('person'),'hex')),
           ('org',encode(sha256('org-wide'),'hex'));
         create temp table user_teams(user_id text,team_id text);
         insert into user_teams values ('ada','t1'),('ada','t2');
         create temp table workflows(id text,team_id text,name text,paused boolean,updated_at text default '2025');
         insert into workflows values
           ('w1','t1','Notes',false,'2025-01-01'),
           ('w2','t2','Empty',true,'2025-01-02'),
           ('w3','private','Hidden',false,'2025-01-03');
         create temp table workflow_steps(id text,workflow_id text,position int,who text,event text,filter text,schedule text,next_run_at text);
         insert into workflow_steps values
           ('s2','w1',2,'{\"type\":\"person\",\"userId\":\"only-person\"}',null,'bad-json',null,null),
           ('s0','w1',0,'not-json',null,null,'0 9 * * *','2026-12-24T09:00:00.000Z'),
           ('s1','w1',1,'{\"type\":\"agent\",\"agentId\":\"pat\"}','task.changed','{\"step\":\"s0\",\"state\":\"done\"}',null,null),
           ('s3','w3',0,'{\"type\":\"agent\",\"agentId\":\"pat\"}',null,null,null,null);
         create temp table documents(id text,parent_kind text,parent_id text,slot text,scope_kind text,scope_id text,status text,body text,position integer,title text);
         insert into documents values
           ('d-old','workflow','s0','prompt','team','t1','active','Old prompt',0,'Zeta'),
           ('d-win','workflow','s0','prompt','user','someone-else','archived','Winning prompt',1,'Alpha'),
           ('d-ord','workflow','s1','ordinary','team','t1','active','Not a prompt',0,'Ord'),
           ('d-doc','document','s1','prompt','team','t1','active','Wrong parent kind',0,'Wrong'),
           ('d-wf','workflow','w1','prompt','team','t1','active','On workflow id',0,'Wf'),
           ('d-priv-a','workflow','s3','prompt','team','private','active','First',0,'Alpha'),
           ('d-priv-b','workflow','s3','prompt','team','private','active','Second',0,'Beta');",
    )
    .await
    .unwrap();
    let db = std::sync::Arc::new(tokio::sync::RwLock::new(db));
    let app = hyperidle_server::router(
        hyperidle_server::Inbox::new(db.clone()),
        "deployment",
        "1.2.3",
    )
    .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    // Auth, method, malformed JSON, content-type, validation, and no_person envelopes.
    assert_eq!(
        search(addr, "wrong", json!({})).await,
        (
            401,
            json!({"error":"Missing or invalid API key","code":"UNAUTHORIZED"})
        )
    );
    assert_eq!(
        raw(addr, "GET", &[("X-API-Key", "person")], "").await,
        (404, json!({"error":"Not found","code":"NOT_FOUND"}))
    );
    for body in ["{bad", ""] {
        assert_eq!(
            raw(
                addr,
                "POST",
                &[
                    ("Content-Type", "application/json"),
                    ("X-API-Key", "deployment"),
                ],
                body,
            )
            .await,
            (
                500,
                json!({"error":"Internal server error","code":"INTERNAL_ERROR"})
            )
        );
    }
    for (input, code, path) in [
        (json!({"actor":"ada"}), "unrecognized_keys", json!([])),
        (json!({"a":1,"b":2}), "unrecognized_keys", json!([])),
        (json!({"ids":[1]}), "invalid_type", json!(["ids", 0])),
        (json!({"teamIds":null}), "invalid_type", json!(["teamIds"])),
        (json!({"agentId":false}), "invalid_type", json!(["agentId"])),
        (json!([]), "invalid_type", json!([])),
    ] {
        let (status, error) = search(addr, "deployment", input).await;
        assert_eq!(status, 400);
        assert_eq!(error["code"], "VALIDATION_ERROR");
        assert_eq!(error["details"]["issues"][0]["code"], code);
        assert_eq!(error["details"]["issues"][0]["path"], path);
    }
    let no_person = json!({"ok":false,"problems":[{"code":"no_person","message":"This key belongs to no one yet. Start HyperIdle or join a team first."}]});
    assert_eq!(
        search(addr, "deployment", json!({})).await,
        (403, no_person.clone())
    );
    assert_eq!(
        raw(addr, "POST", &[("X-API-Key", "deployment")], "").await,
        (403, no_person)
    );

    // Missing/non-JSON Content-Type defaults to {} (Hono parity); charset parameter accepted.
    let (status, out) = raw(addr, "POST", &[("X-API-Key", "person")], "").await;
    assert_eq!((status, ids(&out)), (200, vec!["w1", "w2"]));
    let (status, out) = raw(
        addr,
        "POST",
        &[
            ("Content-Type", "application/json; charset=utf-8"),
            ("X-API-Key", "person"),
        ],
        "{}",
    )
    .await;
    assert_eq!((status, ids(&out)), (200, vec!["w1", "w2"]));

    // Team filtering without agentId (multi-team actor): empty teamIds, subset, intersection, hidden team, ids.
    assert_eq!(
        ids(&search(addr, "person", json!({"teamIds":[]})).await.1),
        vec!["w1", "w2"]
    );
    assert_eq!(
        ids(&search(addr, "person", json!({"teamIds":["t2"]})).await.1),
        vec!["w2"]
    );
    assert_eq!(
        ids(&search(addr, "person", json!({"teamIds":["t1","private"]}))
            .await
            .1),
        vec!["w1"]
    );
    assert_eq!(
        ids(&search(addr, "person", json!({"ids":["w1","w3"]})).await.1),
        vec!["w1"]
    );
    assert_eq!(
        ids(&search(addr, "person", json!({"agentId":""})).await.1),
        vec!["w1", "w2"]
    );
    for input in [
        json!({"teamIds":["private"]}),
        json!({"ids":[]}),
        json!({"ids":["w3"]}),
        json!({"agentId":"other"}),
        json!({"agentId":"only-person"}),
    ] {
        assert_eq!(
            search(addr, "person", input).await,
            (200, json!({"ok":true,"data":[]}))
        );
    }

    // Mixed ordered steps, fallback who, filter/schedule, prompt order/visibility, and missing prompts.
    let (status, out) = search(addr, "person", json!({"ids":["w1","w2"]})).await;
    assert_eq!(status, 200, "{out}");
    assert_eq!(
        out,
        json!({
            "ok": true,
            "data": [
                {
                    "id": "w1",
                    "teamId": "t1",
                    "name": "Notes",
                    "paused": false,
                    "steps": [
                        {
                            "id": "s0",
                            "who": {"type": "program", "program": "claude"},
                            "event": null,
                            "filter": null,
                            "schedule": "0 9 * * *",
                            "nextRunAt": "2026-12-24T09:00:00.000Z",
                            "prompt": "Winning prompt",
                            "documentId": "d-win"
                        },
                        {
                            "id": "s1",
                            "who": {"type": "agent", "agentId": "pat"},
                            "event": "task.changed",
                            "filter": {"step": "s0", "state": "done"},
                            "schedule": null,
                            "nextRunAt": null,
                            "prompt": "",
                            "documentId": null
                        },
                        {
                            "id": "s2",
                            "who": {"type": "person", "userId": "only-person"},
                            "event": null,
                            "filter": null,
                            "schedule": null,
                            "nextRunAt": null,
                            "prompt": "",
                            "documentId": null
                        }
                    ]
                },
                {
                    "id": "w2",
                    "teamId": "t2",
                    "name": "Empty",
                    "paused": true,
                    "steps": []
                }
            ]
        })
    );

    // agentId filter retains full workflow with all steps and ignores person steps with matching userId.
    let (status, out) = search(addr, "person", json!({"agentId":"pat"})).await;
    assert_eq!((status, ids(&out)), (200, vec!["w1"]));
    assert_eq!(out["data"][0]["steps"].as_array().unwrap().len(), 3);

    // Org-wide (no-team) actor sees all teams and can filter any team without agentId.
    assert_eq!(
        ids(&search(addr, "org-wide", json!({})).await.1),
        vec!["w1", "w2", "w3"]
    );
    let (status, out) = search(addr, "org-wide", json!({"teamIds":["private"]})).await;
    assert_eq!((status, ids(&out)), (200, vec!["w3"]));
    assert_eq!(out["data"][0]["steps"][0]["documentId"], "d-priv-b");
    assert_eq!(out["data"][0]["steps"][0]["prompt"], "Second");
    assert_eq!(
        ids(&search(addr, "org-wide", json!({"agentId":"pat"})).await.1),
        vec!["w1", "w3"]
    );

    // Corrupted NULL row and DB loss return 500 instead of panicking.
    db.read()
        .await
        .execute(
            "insert into workflows values ('w-bad','t1',null,false)",
            &[],
        )
        .await
        .unwrap();
    assert_eq!(
        search(addr, "person", json!({"ids":["w-bad"]})).await,
        (
            500,
            json!({"error":"Internal server error","code":"INTERNAL_ERROR"})
        )
    );
    driver.abort();
    let _ = driver.await;
    assert_eq!(
        search(addr, "person", json!({})).await,
        (
            500,
            json!({"error":"Internal server error","code":"INTERNAL_ERROR"})
        )
    );
    server.abort();
}
