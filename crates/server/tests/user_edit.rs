use futures_util::StreamExt;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::net::SocketAddr;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;

mod support;
use support::action;
#[path = "support/sockets.rs"]
mod sockets;
use sockets::*;
async fn edit(addr: SocketAddr, key: &str, input: Value) -> (u16, Value) {
    action(addr, "edit_user", Some(key), input).await
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn atomic_user_edits() {
    support::migrated(exercise);
}
/// Every live update until the socket goes quiet: its topic, then its kind if it has one.
async fn drain(ws: &mut Ws) -> Vec<String> {
    let mut told = Vec::new();
    while let Ok(Some(Ok(frame))) =
        tokio::time::timeout(std::time::Duration::from_millis(200), ws.next()).await
    {
        let Message::Text(text) = frame else {
            continue;
        };
        let frame: Value = serde_json::from_str(&text).unwrap();
        let topic = frame["topic"].as_str().unwrap().to_owned();
        told.push(match frame["kind"].as_str() {
            Some(kind) => format!("{topic} {kind}"),
            None => topic,
        });
    }
    told
}

/// A person made or changed: the frame the old server sent, with nothing more in it.
async fn person_told(ws: &mut Ws, topic: &str, kind: &str, id: &str) -> Value {
    person_frame(next_ws(ws).await, topic, kind, id)
}

fn person_frame(frame: Value, topic: &str, kind: &str, id: &str) -> Value {
    let (change, at) = (frame["data"]["id"].clone(), frame["data"]["at"].clone());
    assert!(change.is_string() && at.is_string(), "{frame}");
    assert_eq!(
        frame,
        json!({"type":"update","topic":topic,"kind":kind,"data":{"id":change,"objectId":id,"at":at}})
    );
    frame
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

    // A failed identity insert leaves what was saved before it, and sends no user live update (matching old server).
    let failing = json!({"id":"me","name":"Kept","teams":["Team","New"],"identity":"FAIL"});
    let (st, v) = call(failing).await;
    assert_eq!(st, 500, "{v}");
    expect_no_ws(&mut ws).await;
    let ok: bool = db
        .read()
        .await
        .query_one(
            "SELECT name='Kept'
               AND EXISTS(SELECT FROM teams WHERE name='New')
               AND EXISTS(SELECT FROM changes WHERE object_id='me')
               AND NOT EXISTS(SELECT FROM documents WHERE parent_id='me')
             FROM users WHERE id='me'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert!(ok);
    let back = json!({"id":"me","name":"Me","teams":["Team"]});
    assert_eq!(call(back).await.0, 200);
    let mut ws = ws_connect(addr, "secret", &["users", "user:me", "documents"]).await;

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
    // Post-commit WS receives documents then users (never user:me), matching old order.
    assert_eq!(next_ws(&mut ws).await["kind"], "document.created");
    person_told(&mut ws, "users", "user.created", &id).await;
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
    assert_eq!(next_ws(&mut ws).await["kind"], "document.created");
    person_told(&mut ws, "users", "user.created", &rc_id).await;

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
    person_told(&mut ws, "users", "user.created", &team_bot_id).await;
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
    person_told(&mut ws, "users", "user.changed", &team_bot_id).await;

    // key_alone: refuses combining key:new with any other field; emits no WS.
    assert_eq!(
        call(json!({"id":id,"key":"new","name":"Changed"})).await.1["problems"][0]["code"],
        "key_alone"
    );
    expect_no_ws(&mut ws).await;

    // A failed key rotation leaves the edit before it saved, and leaks no key.
    db.read()
        .await
        .batch_execute(&format!(
            "ALTER TABLE users ADD CONSTRAINT block_key CHECK(id<>'{id}' OR key_hash IS NULL)"
        ))
        .await
        .unwrap();
    let (st, err_v) = call(json!({"id":id,"key":"new"})).await;
    assert_eq!(st, 500);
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
        1
    );
    // Failed later step does not emit user live update (old server skips eventBus.emit on throw).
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
    let ws_frame = person_told(&mut ws, "users", "user.changed", &id).await;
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
            "SELECT \"before\", \"after\" FROM changes WHERE object='user' AND object_id=$1 AND kind='changed' LIMIT 1",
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
    person_told(&mut ws, "users", "user.changed", &id).await;
    person_told(&mut bot_ws, &format!("user:{id}"), "user.changed", &id).await;
    let (st, v2) = call(json!({"id":id,"key":"new"})).await;
    assert_eq!(st, 200, "{v2}");
    let key2 = v2["data"]["key"].as_str().unwrap();
    assert_ne!(key2, key);
    // The change, and that the old socket has gone: whichever is first.
    let mut told = [next_ws(&mut ws).await, next_ws(&mut ws).await];
    told.sort_by_key(|frame| frame["kind"].is_null());
    let [change, presence] = told;
    person_frame(change, "users", "user.changed", &id);
    assert_eq!(presence, json!({"type":"update","topic":"users"}));
    // Old bot WS must close instead of receiving the update.
    let bot_next = tokio::time::timeout(Duration::from_secs(2), bot_ws.next())
        .await
        .expect("old bot ws should close");
    assert!(
        matches!(bot_next, None | Some(Ok(Message::Close(_)))),
        "expected old runner WS disconnect, got {bot_next:?}"
    );
    assert_eq!(
        edit(addr, &key, json!({"id":id,"what":"second"})).await.0,
        401
    );

    // Empty inbox:{} is a no-op (no audit row, no WS nudge); marking the inbox sends nothing.
    assert_eq!(call(json!({"id":"me","inbox":{}})).await.0, 200);
    expect_no_ws(&mut ws).await;
    // Marking the inbox changes nothing about the person, so nothing is sent.
    assert_eq!(call(json!({"id":"me","inbox":{"seen":"all"}})).await.0, 200);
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
    // A failed archive leaves the retirement saved and the documents as they were, with no user live update.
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
        500
    );
    let half: bool = db
        .read()
        .await
        .query_one(
            "SELECT u.status='retired' AND d.status='active'
             FROM users u JOIN documents d ON d.id=$2 WHERE u.id=$1",
            &[&id, &doc_id],
        )
        .await
        .unwrap()
        .get(0);
    assert!(half);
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
    // Each archived document is told of like any saved document, followed by users.
    let told = drain(&mut other_ws).await;
    assert_eq!(
        told.last().map(String::as_str),
        Some("users user.changed"),
        "{told:?}"
    );
    assert!(
        told.contains(&format!("document:{doc_id} document.changed")),
        "{told:?}"
    );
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
    let told = drain(&mut other_ws).await;
    assert!(
        told.iter().any(|t| t.starts_with("users user.")),
        "{told:?}"
    );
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
    person_told(&mut other_ws, "users", "user.created", &pc_id).await;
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
    person_told(&mut other_ws, "users", "user.changed", &pc_id).await;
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
    let told = drain(&mut other_ws).await;
    assert!(
        told.iter().any(|t| t.starts_with("users user.")),
        "{told:?}"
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

    let (st, key) = call(json!({"id":team_bot_id,"key":"new"})).await;
    assert_eq!(st, 200, "{key}");
    let mut agent = ws_connect(addr, key["data"]["key"].as_str().unwrap(), &[]).await;
    db.read().await.execute("INSERT INTO agent_sessions(id,agent_id,state,attempt) VALUES ('q',$1,'queued',1),('r',$1,'running',1)",&[&team_bot_id]).await.unwrap();
    let (st, reply) = call(json!({"id":"me","defaultRunnerFor":"t"})).await;
    assert_eq!(st, 200, "{reply}");
    assert_eq!(db.read().await.query("SELECT FROM agent_sessions WHERE agent_id=$1 AND state='ended' AND outcome='stopped' AND ended_at IS NOT NULL",&[&team_bot_id]).await.unwrap().len(),2);
    assert!(matches!(
        tokio::time::timeout(Duration::from_secs(2), agent.next())
            .await
            .unwrap(),
        None | Some(Err(_)) | Some(Ok(Message::Close(_)))
    ));
    drop(agent);

    // Partial failure mid-retire: identity succeeds (emits document.created), doc 1 archives (emits document.changed),
    // doc 2 fails -> 500, no `users` live update, doc 1 stays archived, doc 2 stays active.
    let (st, partial_bot) = call(json!({"kind":"ai","name":"HalfRetire","teams":["Team"]})).await;
    assert_eq!(st, 200, "{partial_bot}");
    let p_id = partial_bot["data"]["user"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    // Wait until HalfRetire's user.created arrives, which guarantees all earlier presence
    // connect/disconnect "users" updates from `agent` have been consumed even under heavy load.
    loop {
        let frame = next_ws(&mut other_ws).await;
        if frame["topic"] == "users"
            && frame["kind"] == "user.created"
            && frame["data"]["objectId"] == p_id
        {
            break;
        }
    }
    db.read()
        .await
        .execute(
            "INSERT INTO documents(id,title,body,format,status,slot,scope_kind,scope_id,parent_kind,parent_id,version,updated_by,created_at,updated_at,position) VALUES
             ('p_doc_1','A','ok','markdown','active','ordinary','factory',NULL,'agent',$1,1,'me','2025','2025',1),
             ('p_doc_2','B','STOP','markdown','active','ordinary','factory',NULL,'agent',$1,1,'me','2025','2025',2)",
            &[&p_id],
        )
        .await
        .unwrap();
    db.read()
        .await
        .batch_execute("ALTER TABLE documents ADD CONSTRAINT stop_doc2 CHECK(body<>'STOP' OR status<>'archived')")
        .await
        .unwrap();
    let (st, _) = call(json!({"id":p_id,"status":"retired","identity":"Hello"})).await;
    assert_eq!(st, 500);
    let told = drain(&mut other_ws).await;
    assert!(
        told.contains(&"documents document.created".to_owned()),
        "{told:?}"
    );
    assert!(
        told.contains(&"documents document.changed".to_owned()),
        "{told:?}"
    );
    assert!(
        !told.contains(&"users".to_owned()),
        "no users nudge on partial failure: {told:?}"
    );
    let p_statuses: Vec<(String, String)> = db
        .read()
        .await
        .query(
            "SELECT id, status FROM documents WHERE id IN ('p_doc_1','p_doc_2') ORDER BY id",
            &[],
        )
        .await
        .unwrap()
        .into_iter()
        .map(|r| (r.get(0), r.get(1)))
        .collect();
    assert_eq!(
        p_statuses,
        vec![
            ("p_doc_1".into(), "archived".into()),
            ("p_doc_2".into(), "active".into())
        ]
    );
    db.read()
        .await
        .batch_execute("ALTER TABLE documents DROP CONSTRAINT stop_doc2")
        .await
        .unwrap();

    // Retiring an agent with 0, 1, 201, and already-archived documents + two concurrent retires.
    let (st, b0) = call(json!({"kind":"ai","name":"ZeroDocs","teams":["Team"]})).await;
    assert_eq!(st, 200);
    let b0_id = b0["data"]["user"]["id"].as_str().unwrap().to_owned();
    assert_eq!(call(json!({"id":b0_id,"status":"retired"})).await.0, 200);

    let (st, b201) = call(json!({"kind":"ai","name":"ManyDocs","teams":["Team"]})).await;
    assert_eq!(st, 200);
    let b201_id = b201["data"]["user"]["id"].as_str().unwrap().to_owned();
    // Seed 201 docs (0..201 in position order), with doc #0 already archived at version 2.
    db.read()
        .await
        .execute(
            "INSERT INTO documents(id,title,body,format,status,slot,scope_kind,scope_id,parent_kind,parent_id,version,updated_by,created_at,updated_at,position)
             SELECT 'many_'||lpad(g::text,3,'0'), 'Doc '||lpad(g::text,3,'0'), 'B', 'markdown',
                    CASE WHEN g=0 THEN 'archived' ELSE 'active' END,
                    'ordinary', 'factory', NULL, 'agent', $1,
                    CASE WHEN g=0 THEN 2 ELSE 1 END,
                    'me', '2025', '2025', g
             FROM generate_series(0, 200) g",
            &[&b201_id],
        )
        .await
        .unwrap();
    assert_eq!(
        edit(
            addr,
            "other-secret",
            json!({"id":b201_id,"status":"retired"})
        )
        .await
        .0,
        200
    );
    let summary = db
        .read()
        .await
        .query_one(
            "SELECT
               (SELECT count(*) FROM documents WHERE parent_id=$1 AND status='archived'),
               (SELECT status FROM documents WHERE id='many_200'),
               (SELECT version FROM documents WHERE id='many_000'),
               (SELECT count(*) FROM changes WHERE object='document' AND object_id LIKE 'many_%')",
            &[&b201_id],
        )
        .await
        .unwrap();
    assert_eq!(
        (
            summary.get::<_, i64>(0),
            summary.get::<_, &str>(1),
            summary.get::<_, i32>(2),
            summary.get::<_, i64>(3)
        ),
        (200, "active", 3, 200)
    );

    // Two people retiring the same agent concurrently both succeed cleanly.
    let (st, race_bot) =
        call(json!({"kind":"ai","name":"RaceBot","teams":["Team"],"identity":"Bio"})).await;
    assert_eq!(st, 200);
    let race_id = race_bot["data"]["user"]["id"].as_str().unwrap().to_owned();
    let (r1, r2) = tokio::join!(
        edit(addr, "secret", json!({"id":race_id,"status":"retired"})),
        edit(
            addr,
            "other-secret",
            json!({"id":race_id,"status":"retired"})
        ),
    );
    assert_eq!((r1.0, r2.0), (200, 200));
    let race_doc_ver: i32 = db
        .read()
        .await
        .query_one(
            "SELECT version FROM documents WHERE id=$1",
            &[&format!("doc_af_{race_id}")],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(race_doc_ver, 3);

    // Lost DB connection inside a later step (retire/archive) returns 500, saves nothing, and sends no WS update.
    let (st, drop_bot) =
        call(json!({"kind":"ai","name":"DropBot","teams":["Team"],"identity":"Stay"})).await;
    assert_eq!(st, 200);
    let drop_id = drop_bot["data"]["user"]["id"].as_str().unwrap().to_owned();
    let _ = drain(&mut other_ws).await;
    // Create a second server whose DB connection is terminated by pg_terminate_backend while blocked on documents lock.
    let (drop_db, drop_conn) = url
        .parse::<tokio_postgres::Config>()
        .unwrap()
        .dbname(schema)
        .connect(tokio_postgres::NoTls)
        .await
        .unwrap();
    tokio::spawn(drop_conn);
    drop_db
        .batch_execute("SET search_path=public")
        .await
        .unwrap();
    let drop_pid: i32 = drop_db
        .query_one("SELECT pg_backend_pid()", &[])
        .await
        .unwrap()
        .get(0);
    let drop_app = hyperidle_server::router(
        hyperidle_server::Inbox::new(std::sync::Arc::new(tokio::sync::RwLock::new(drop_db))),
        "deployment",
        "1",
    )
    .unwrap();
    let drop_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let drop_addr = drop_listener.local_addr().unwrap();
    let drop_server =
        tokio::spawn(async move { axum::serve(drop_listener, drop_app).await.unwrap() });
    let mut drop_ws = ws_connect(drop_addr, "secret", &["users", "documents"]).await;
    let _ = drain(&mut drop_ws).await;
    // Hold the document advisory lock (104730) on the main connection so archive blocks inside `later()`, then kill drop_db!
    let (lock_db, lock_conn) = url
        .parse::<tokio_postgres::Config>()
        .unwrap()
        .dbname(schema)
        .connect(tokio_postgres::NoTls)
        .await
        .unwrap();
    tokio::spawn(lock_conn);
    lock_db
        .batch_execute("SET search_path=public; BEGIN; SELECT pg_advisory_xact_lock(104730, hashtext(current_schema()));")
        .await
        .unwrap();
    let req = tokio::spawn(edit(
        drop_addr,
        "secret",
        json!({"id":drop_id,"status":"retired"}),
    ));
    // Wait until drop_pid is waiting on the advisory lock, then terminate its backend.
    for _ in 0..50 {
        let waiting: bool = db
            .read()
            .await
            .query_one(
                "SELECT EXISTS(SELECT FROM pg_stat_activity WHERE pid=$1 AND wait_event_type='Lock')",
                &[&drop_pid],
            )
            .await
            .unwrap()
            .get(0);
        if waiting {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    db.read()
        .await
        .execute("SELECT pg_terminate_backend($1)", &[&drop_pid])
        .await
        .unwrap();
    lock_db.batch_execute("ROLLBACK").await.unwrap();
    let (drop_st, _) = req.await.unwrap();
    assert_eq!(
        drop_st, 500,
        "lost DB inside retire archive must return 500, never 200"
    );
    assert!(drain(&mut drop_ws).await.is_empty());
    let still_active: (String, String) = {
        let r = db
            .read()
            .await
            .query_one(
                "SELECT u.status, d.status FROM users u JOIN documents d ON d.id=$2 WHERE u.id=$1",
                &[&drop_id, &format!("doc_af_{drop_id}")],
            )
            .await
            .unwrap();
        (r.get(0), r.get(1))
    };
    assert_eq!(still_active, ("active".into(), "active".into()));
    drop_server.abort();
    server.abort();
}
