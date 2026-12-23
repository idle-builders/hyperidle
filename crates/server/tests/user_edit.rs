use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::net::SocketAddr;
use std::time::Duration;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async, tungstenite::Message};

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

async fn raw_path(
    addr: SocketAddr,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> (u16, Value) {
    let mut socket = TcpStream::connect(addr).await.unwrap();
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: localhost\r\n");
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

async fn action(addr: SocketAddr, name: &str, key: Option<&str>, input: Value) -> (u16, Value) {
    let payload = input.to_string();
    let mut headers = vec![("Content-Type", "application/json")];
    if let Some(key) = key {
        headers.push(("X-API-Key", key));
    }
    raw_path(
        addr,
        "POST",
        &format!("/api/actions/{name}"),
        &headers,
        &payload,
    )
    .await
}

async fn edit(addr: SocketAddr, key: &str, input: Value) -> (u16, Value) {
    action(addr, "edit_user", Some(key), input).await
}

async fn next_ws(ws: &mut Ws) -> Value {
    let msg = tokio::time::timeout(Duration::from_secs(2), ws.next())
        .await
        .expect("ws frame")
        .expect("ws open")
        .expect("ws ok");
    serde_json::from_str(msg.to_text().unwrap()).unwrap()
}

async fn ws_connect(addr: SocketAddr, key: &str, topics: &[&str]) -> Ws {
    let (st, tok) = raw_path(
        addr,
        "POST",
        "/api/auth/ws-token",
        &[("Content-Type", "application/json"), ("X-API-Key", key)],
        "{}",
    )
    .await;
    assert_eq!(st, 200, "{tok}");
    let (mut ws, _) = connect_async(format!(
        "ws://{addr}/api/ws?token={}",
        tok["token"].as_str().unwrap()
    ))
    .await
    .unwrap();
    assert_eq!(next_ws(&mut ws).await, json!({"type":"connected"}));
    for topic in topics {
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
    ws
}

async fn expect_no_ws(ws: &mut Ws) {
    let got = tokio::time::timeout(Duration::from_millis(120), ws.next()).await;
    assert!(got.is_err(), "unexpected WS frame: {got:?}");
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn atomic_user_edits() {
    let url = std::env::var("HYPERIDLE_TEST_PG").unwrap();
    let mut admin = postgres::Client::connect(&url, postgres::NoTls).unwrap();
    let schema = format!("user_edits_{}", std::process::id());
    admin
        .batch_execute(&format!("CREATE DATABASE {schema}"))
        .unwrap();
    let test = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut config = url.parse::<postgres::Config>().unwrap();
        config.dbname(&schema);
        hyperidle_storage::migrate(
            &mut config.connect(postgres::NoTls).unwrap(),
            hyperidle_storage::Store::LocalWorkspace,
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../framework/db/drizzle"),
        )
        .unwrap();
        tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(exercise(&url, &schema));
    }));
    admin
        .batch_execute(&format!("DROP DATABASE {schema} WITH (FORCE)"))
        .unwrap();
    if let Err(e) = test {
        std::panic::resume_unwind(e)
    }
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
    let call = async |input: Value| edit(addr, "secret", input).await;

    // Subscribe to real WS topics as `me`.
    let mut ws = ws_connect(addr, "secret", &["users", "user:me", "documents"]).await;

    // Auth & system_actor gates (no DB mutation, no WS frames).
    assert_eq!(
        action(addr, "edit_user", None, json!({"id":"me","what":"x"}))
            .await
            .0,
        401
    );
    let (st, v) = action(
        addr,
        "edit_user",
        Some("deployment"),
        json!({"id":"me","what":"x"}),
    )
    .await;
    assert_eq!(
        (st, v["problems"][0]["code"].as_str()),
        (403, Some("no_person"))
    );
    let (st, v) = call(json!({"id":"system:propagation","what":"x"})).await;
    assert_eq!(
        (
            st,
            v["problems"][0]["code"].as_str(),
            v["problems"][0].get("path")
        ),
        (422, Some("system_actor"), None)
    );
    expect_no_ws(&mut ws).await;

    // Atomic rollback on identity insert failure: reverts user, team, changes, and emits zero WS updates.
    let (st, v) = call(json!({"id":"me","name":"Wrong","teams":["New"],"identity":"FAIL"})).await;
    assert_eq!(st, 503, "{v}");
    let ok: bool = db
        .read()
        .await
        .query_one(
            "SELECT name='Me'
               AND NOT EXISTS(SELECT FROM teams WHERE name='New')
               AND NOT EXISTS(SELECT FROM changes WHERE object_id='me')
             FROM users WHERE id='me'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert!(ok);
    expect_no_ws(&mut ws).await;

    // Create owned agent with identity whose leading ATX H1 matches title -> heading stripped atomically.
    let (st, v) = call(json!({
        "kind": "ai",
        "name": "Bot",
        "ownerUserId": "me",
        "teams": ["Team"],
        "identity": "\n# Bot — identity ###\n\nKeep"
    }))
    .await;
    assert_eq!(st, 200, "{v}");
    let id = v["data"]["user"]["id"].as_str().unwrap().to_owned();
    let doc_id = format!("doc_af_{id}");
    assert_eq!(v["data"]["documentIds"][0]["slot"], "agent_file");
    assert_eq!(v["data"]["documentIds"][0]["id"], doc_id);
    assert_eq!(v["data"]["inbox"], json!([]));
    // Post-commit WS receives users + documents (never user:me).
    assert_eq!(
        next_ws(&mut ws).await,
        json!({"type":"update","topic":"users"})
    );
    assert_eq!(
        next_ws(&mut ws).await,
        json!({"type":"update","topic":"documents"})
    );
    let stored_body: String = db
        .read()
        .await
        .query_one("SELECT body FROM documents WHERE id=$1", &[&doc_id])
        .await
        .unwrap()
        .get(0);
    assert_eq!(stored_body, "Keep");
    let doc_after: String = db
        .read()
        .await
        .query_one(
            "SELECT \"after\" FROM changes WHERE object='document' AND object_id=$1 AND kind='created'",
            &[&doc_id],
        )
        .await
        .unwrap()
        .get(0);
    let doc_after: Value = serde_json::from_str(&doc_after).unwrap();
    assert_eq!(doc_after["body"], "Keep");
    assert_eq!(doc_after["title"], "Bot — identity");
    assert_eq!(doc_after["slot"], "agent_file");

    // Existing identity is never overwritten, writes no change, emits no WS.
    assert_eq!(call(json!({"id":id,"identity":"FAIL"})).await.0, 200);
    expect_no_ws(&mut ws).await;

    // Creating an agent with status:"retired" and identity keeps the identity active (create never archives).
    let (st, retired_create) = call(json!({
        "kind": "ai",
        "name": "RetiredAtBirth",
        "ownerUserId": "me",
        "teams": ["Team"],
        "status": "retired",
        "identity": "RetiredAtBirth — identity\n===\n\nBorn retired"
    }))
    .await;
    assert_eq!(st, 200, "{retired_create}");
    let rc_id = retired_create["data"]["user"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let rc_doc_id = format!("doc_af_{rc_id}");
    assert_eq!(retired_create["data"]["documentIds"][0]["id"], rc_doc_id);
    let rc_row = db
        .read()
        .await
        .query_one(
            "SELECT status, version, body FROM documents WHERE id=$1",
            &[&rc_doc_id],
        )
        .await
        .unwrap();
    assert_eq!(
        (
            rc_row.get::<_, &str>(0),
            rc_row.get::<_, i32>(1),
            rc_row.get::<_, &str>(2)
        ),
        ("active", 1, "Born retired")
    );
    assert_eq!(
        next_ws(&mut ws).await,
        json!({"type":"update","topic":"users"})
    );
    assert_eq!(
        next_ws(&mut ws).await,
        json!({"type":"update","topic":"documents"})
    );

    // Permissions: own_profile_only, cannot_retire, yourself_only, person_only, agents_only, not_assigned_to_you.
    assert_eq!(
        call(json!({"id":"other","name":"Hack"})).await.1["problems"][0]["code"],
        "own_profile_only"
    );
    assert_eq!(
        call(json!({"id":"other","avatarUrl":null})).await.1["problems"][0]["code"],
        "own_profile_only"
    );
    assert_eq!(
        call(json!({"id":"me","status":"retired"})).await.1["problems"][0]["code"],
        "cannot_retire"
    );
    assert_eq!(
        call(json!({"id":"sys","status":"retired"})).await.1["problems"][0]["code"],
        "cannot_retire"
    );
    assert_eq!(
        call(json!({"id":"other","inbox":{"seen":"all"}})).await.1["problems"][0]["code"],
        "yourself_only"
    );
    assert_eq!(
        call(json!({"id":id,"follows":{"add":[{"event":"task.changed"}]}}))
            .await
            .1["problems"][0]["code"],
        "person_only"
    );
    assert_eq!(
        call(json!({"id":"me","key":"new"})).await.1["problems"][0]["code"],
        "agents_only"
    );
    assert_eq!(
        call(json!({"id":"sys","key":"new"})).await.1["problems"][0]["code"],
        "agents_only"
    );
    // Owned agent: another user even in the same team is refused key:new.
    assert_eq!(
        edit(addr, "other-secret", json!({"id":id,"key":"new"}))
            .await
            .1["problems"][0]["code"],
        "not_assigned_to_you"
    );
    // Unowned team agent: team member allowed, outsider refused.
    let (st, team_bot) = call(json!({"kind":"ai","name":"TeamBot","teams":["Team"]})).await;
    assert_eq!(st, 200, "{team_bot}");
    let team_bot_id = team_bot["data"]["user"]["id"].as_str().unwrap().to_owned();
    assert_eq!(
        next_ws(&mut ws).await,
        json!({"type":"update","topic":"users"})
    );
    assert_eq!(
        edit(
            addr,
            "outsider-secret",
            json!({"id":team_bot_id,"key":"new"})
        )
        .await
        .1["problems"][0]["code"],
        "not_assigned_to_you"
    );
    let (st, tb_key) = edit(addr, "other-secret", json!({"id":team_bot_id,"key":"new"})).await;
    assert_eq!(st, 200, "{tb_key}");
    assert_eq!(tb_key["data"]["key"].as_str().unwrap().len(), 64);
    assert_eq!(
        next_ws(&mut ws).await,
        json!({"type":"update","topic":"users"})
    );

    // key_alone: refuses combining key:new with any other field; emits no WS.
    assert_eq!(
        call(json!({"id":id,"key":"new","name":"Changed"})).await.1["problems"][0]["code"],
        "key_alone"
    );
    expect_no_ws(&mut ws).await;

    // Rollback on key rotation failure: no change row, no WS nudge, no key leaked.
    db.read()
        .await
        .batch_execute(&format!(
            "ALTER TABLE users ADD CONSTRAINT block_key CHECK(id<>'{id}' OR key_hash IS NULL)"
        ))
        .await
        .unwrap();
    let (st, err_v) = call(json!({"id":id,"key":"new"})).await;
    assert_eq!(st, 503);
    assert!(err_v.get("data").is_none());
    assert_eq!(
        db.read()
            .await
            .query_one(
                "SELECT count(*) FROM changes WHERE object_id=$1 AND kind='changed'",
                &[&id],
            )
            .await
            .unwrap()
            .get::<_, i64>(0),
        0
    );
    expect_no_ws(&mut ws).await;
    db.read()
        .await
        .batch_execute("ALTER TABLE users DROP CONSTRAINT block_key")
        .await
        .unwrap();

    // Key rotation: returns raw 64-hex key once, stores only sha256 hash, audits keyRotated without raw key,
    // nudges users without leaking key, and disconnects old runner WS on re-rotation.
    let (st, v) = call(json!({"id":id,"key":"new"})).await;
    assert_eq!(st, 200, "{v}");
    let key = v["data"]["key"].as_str().unwrap().to_owned();
    assert_eq!(key.len(), 64);
    assert!(key.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')));
    assert_eq!(v["data"]["user"]["hasKey"], true);
    assert!(v["data"]["user"].get("keyHash").is_none());
    let ws_frame = next_ws(&mut ws).await;
    assert_eq!(ws_frame, json!({"type":"update","topic":"users"}));
    assert!(!ws_frame.to_string().contains(&key));
    let expected_hash = format!("{:x}", Sha256::digest(key.as_bytes()));
    let db_hash: String = db
        .read()
        .await
        .query_one("SELECT key_hash FROM users WHERE id=$1", &[&id])
        .await
        .unwrap()
        .get(0);
    assert_eq!(db_hash, expected_hash);
    assert_ne!(db_hash, key);
    let change_row = db
        .read()
        .await
        .query_one(
            "SELECT \"before\", \"after\" FROM changes WHERE object='user' AND object_id=$1 AND kind='changed'",
            &[&id],
        )
        .await
        .unwrap();
    let (before_s, after_s): (&str, &str) = (change_row.get(0), change_row.get(1));
    assert_eq!(serde_json::from_str::<Value>(before_s).unwrap(), json!({}));
    assert_eq!(
        serde_json::from_str::<Value>(after_s).unwrap(),
        json!({"keyRotated": true})
    );
    assert!(!after_s.contains(&key) && !after_s.contains(&expected_hash));
    // open_user & search_users never expose raw key or hash.
    let (_, opened) = action(addr, "open_user", Some("secret"), json!({"id":id})).await;
    assert!(!opened.to_string().contains(&key) && !opened.to_string().contains(&expected_hash));
    let (_, searched) = action(addr, "search_users", Some("secret"), json!({"ids":[id]})).await;
    assert!(!searched.to_string().contains(&key) && !searched.to_string().contains(&expected_hash));

    // Connect a WS as the bot using `key` subscribed to user:<bot>; rotate key -> old WS closes & HTTP 401.
    let mut bot_ws = ws_connect(addr, &key, &[&format!("user:{id}")]).await;
    assert_eq!(
        next_ws(&mut ws).await,
        json!({"type":"update","topic":"users"})
    );
    assert_eq!(
        edit(addr, &key, json!({"id":id,"what":"first"})).await.0,
        200
    );
    assert_eq!(
        next_ws(&mut ws).await,
        json!({"type":"update","topic":"users"})
    );
    assert_eq!(
        next_ws(&mut bot_ws).await,
        json!({"type":"update","topic":format!("user:{id}")})
    );
    let (st, v2) = call(json!({"id":id,"key":"new"})).await;
    assert_eq!(st, 200, "{v2}");
    let key2 = v2["data"]["key"].as_str().unwrap();
    assert_ne!(key2, key);
    assert_eq!(
        next_ws(&mut ws).await,
        json!({"type":"update","topic":"users"})
    );
    // Old bot WS must close instead of receiving the update.
    let bot_next = tokio::time::timeout(Duration::from_secs(2), bot_ws.next())
        .await
        .expect("old bot ws should close");
    assert!(
        matches!(bot_next, None | Some(Ok(Message::Close(_)))),
        "expected old runner WS disconnect, got {bot_next:?}"
    );
    // Disconnect triggers a presence `users` update.
    assert_eq!(
        next_ws(&mut ws).await,
        json!({"type":"update","topic":"users"})
    );
    assert_eq!(
        edit(addr, &key, json!({"id":id,"what":"second"})).await.0,
        401
    );

    // Empty inbox:{} is a no-op (no audit row, no WS nudge); real inbox mark nudges user:me only.
    assert_eq!(call(json!({"id":"me","inbox":{}})).await.0, 200);
    expect_no_ws(&mut ws).await;
    assert_eq!(call(json!({"id":"me","inbox":{"seen":"all"}})).await.0, 200);
    assert_eq!(
        next_ws(&mut ws).await,
        json!({"type":"update","topic":"user:me"})
    );
    expect_no_ws(&mut ws).await;

    // Retirement visibility & atomicity & WS:
    // Seed a skill (visible to all) and a private ordinary doc scoped to `me` (hidden from `other`) under `id`.
    db.read()
        .await
        .execute(
            "INSERT INTO documents(id,title,body,format,status,slot,scope_kind,scope_id,parent_kind,parent_id,version,updated_by,created_at,updated_at,position) VALUES
             ('doc_skill_bot','Skill','S','markdown','active','skill','user',$1,'agent',$1,1,'me','2025','2025',1),
             ('doc_priv_bot','Private','P','markdown','active','ordinary','user','me','agent',$1,1,'me','2025','2025',2)",
            &[&id],
        )
        .await
        .unwrap();
    // Subscribe to doc_af_<id> as `other` (slot='agent_file' is visible to everyone).
    let mut other_ws = ws_connect(
        addr,
        "other-secret",
        &["users", "documents", &format!("document:{doc_id}")],
    )
    .await;
    assert_eq!(
        next_ws(&mut ws).await,
        json!({"type":"update","topic":"users"})
    );
    // First inject a failure on archiving documents -> whole retirement rolls back, zero WS frames!
    db.read()
        .await
        .batch_execute(
            "ALTER TABLE documents ADD CONSTRAINT block_archive CHECK(status<>'archived')",
        )
        .await
        .unwrap();
    assert_eq!(
        edit(addr, "other-secret", json!({"id":id,"status":"retired"}))
            .await
            .0,
        503
    );
    let still_active: bool = db
        .read()
        .await
        .query_one(
            "SELECT u.status='active' AND d.status='active'
             FROM users u JOIN documents d ON d.id=$2 WHERE u.id=$1",
            &[&id, &doc_id],
        )
        .await
        .unwrap()
        .get(0);
    assert!(still_active);
    expect_no_ws(&mut other_ws).await;
    db.read()
        .await
        .batch_execute("ALTER TABLE documents DROP CONSTRAINT block_archive")
        .await
        .unwrap();

    // Now `other` retires `id`: visible docs (`agent_file` + `skill`) archive with updatedBy diff;
    // private ordinary doc scoped to `me` stays active (not readable by `other`).
    assert_eq!(
        edit(addr, "other-secret", json!({"id":id,"status":"retired"}))
            .await
            .0,
        200
    );
    assert_eq!(
        next_ws(&mut other_ws).await,
        json!({"type":"update","topic":"users"})
    );
    assert_eq!(
        next_ws(&mut other_ws).await,
        json!({"type":"update","topic":format!("document:{doc_id}")})
    );
    assert_eq!(
        next_ws(&mut other_ws).await,
        json!({"type":"update","topic":"documents"})
    );
    expect_no_ws(&mut other_ws).await;
    let statuses: Vec<(String, String, i32, String)> = db
        .read()
        .await
        .query(
            "SELECT id, status, version, updated_by FROM documents WHERE parent_id=$1 ORDER BY position",
            &[&id],
        )
        .await
        .unwrap()
        .into_iter()
        .map(|r| (r.get(0), r.get(1), r.get(2), r.get(3)))
        .collect();
    assert_eq!(
        statuses,
        vec![
            (doc_id.clone(), "archived".into(), 2, "other".into()),
            ("doc_skill_bot".into(), "archived".into(), 2, "other".into()),
            ("doc_priv_bot".into(), "active".into(), 1, "me".into()),
        ]
    );
    let archive_change = db
        .read()
        .await
        .query_one(
            "SELECT \"before\", \"after\", actor FROM changes WHERE object='document' AND object_id=$1 AND kind='changed'",
            &[&doc_id],
        )
        .await
        .unwrap();
    assert_eq!(archive_change.get::<_, &str>(2), "other");
    assert_eq!(
        serde_json::from_str::<Value>(archive_change.get(0)).unwrap(),
        json!({"id":doc_id,"status":"active","updatedBy":"me"})
    );
    assert_eq!(
        serde_json::from_str::<Value>(archive_change.get(1)).unwrap(),
        json!({"id":doc_id,"status":"archived","updatedBy":"other"})
    );

    // Edit with both identity + status:"retired" on an agent that had no identity doc yet:
    // inserts & archives doc_af, emits document:<doc> once (not duplicated).
    let tb_doc_id = format!("doc_af_{team_bot_id}");
    assert_eq!(
        call(json!({"id":team_bot_id,"status":"retired","identity":"Brief"}))
            .await
            .0,
        200
    );
    assert_eq!(
        next_ws(&mut other_ws).await,
        json!({"type":"update","topic":"users"})
    );
    assert_eq!(
        next_ws(&mut other_ws).await,
        json!({"type":"update","topic":"documents"})
    );
    expect_no_ws(&mut other_ws).await;
    let tb_doc: (String, i32) = {
        let r = db
            .read()
            .await
            .query_one(
                "SELECT status, version FROM documents WHERE id=$1",
                &[&tb_doc_id],
            )
            .await
            .unwrap();
        (r.get(0), r.get(1))
    };
    assert_eq!(tb_doc, ("archived".into(), 2));

    // plugin_contributions detach: agent detaches only when name/what/discipline actually changes;
    // identity: null creates an empty-body agent_file and detaches any matching document contribution.
    let (st, pc_bot) = call(json!({"kind":"ai","name":"PlugBot","teams":["Team"]})).await;
    assert_eq!(st, 200, "{pc_bot}");
    let pc_id = pc_bot["data"]["user"]["id"].as_str().unwrap().to_owned();
    let pc_doc_id = format!("doc_af_{pc_id}");
    assert_eq!(
        next_ws(&mut other_ws).await,
        json!({"type":"update","topic":"users"})
    );
    db.read()
        .await
        .execute(
            "INSERT INTO plugins(id,name,version,state,scope_kind,scope_team_id,source_kind,source_address,installed_at,updated_at)
             VALUES ('p1','p1','1.0.0','enabled','team','t','bundled','p1','2025','2025');
             ",
            &[],
        )
        .await
        .unwrap();
    db.read()
        .await
        .execute(
            "INSERT INTO plugin_contributions(id,plugin_id,kind,entity_id,created_at) VALUES
             ('pc_a','p1','agent',$1,'2025'),
             ('pc_d','p1','document',$2,'2025')",
            &[&pc_id, &pc_doc_id],
        )
        .await
        .unwrap();
    // No-op name + health edit must NOT detach agent contribution.
    assert_eq!(
        call(json!({"id":pc_id,"name":"PlugBot","health":"ok"}))
            .await
            .0,
        200
    );
    assert_eq!(
        next_ws(&mut other_ws).await,
        json!({"type":"update","topic":"users"})
    );
    let detached_a: Option<String> = db
        .read()
        .await
        .query_one(
            "SELECT detached_by FROM plugin_contributions WHERE id='pc_a'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(detached_a, None);
    // Changing `what` + creating empty identity via `identity: null` detaches both.
    assert_eq!(
        call(json!({"id":pc_id,"what":"Writes","identity":null}))
            .await
            .0,
        200
    );
    assert_eq!(
        next_ws(&mut other_ws).await,
        json!({"type":"update","topic":"users"})
    );
    assert_eq!(
        next_ws(&mut other_ws).await,
        json!({"type":"update","topic":"documents"})
    );
    let detached: Vec<(String, Option<String>)> = db
        .read()
        .await
        .query(
            "SELECT id, detached_by FROM plugin_contributions WHERE id IN ('pc_a','pc_d') ORDER BY id",
            &[],
        )
        .await
        .unwrap()
        .into_iter()
        .map(|r| (r.get(0), r.get(1)))
        .collect();
    assert_eq!(
        detached,
        vec![
            ("pc_a".into(), Some("me".into())),
            ("pc_d".into(), Some("me".into())),
        ]
    );
    let null_body: String = db
        .read()
        .await
        .query_one("SELECT body FROM documents WHERE id=$1", &[&pc_doc_id])
        .await
        .unwrap()
        .get(0);
    assert_eq!(null_body, "");

    server.abort();
}
