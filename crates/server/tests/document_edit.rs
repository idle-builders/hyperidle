#[path = "support/sockets.rs"]
mod sockets;
mod support;
use serde_json::{Value, json};
use sockets::*;
use tokio::net::TcpListener;
#[test]
#[ignore = "requires disposable PostgreSQL"]
fn document_writes() {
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
        "SET search_path=public;
         INSERT INTO users(id,name,kind,role,status,created_at,key_hash,owner_user_id,run) VALUES
           ('me','Me','human','member','active','2025',encode(sha256('secret'),'hex'),NULL,false),
           ('other','Other','human','member','active','2025',encode(sha256('other-secret'),'hex'),NULL,false),
           ('outsider','Outsider','human','member','active','2025',encode(sha256('outsider-secret'),'hex'),NULL,false),
           ('bot','Bot','ai','agent','active','2025',encode(sha256('bot-secret'),'hex'),'me',false),
           ('runner','Runner','ai','agent','active','2025',encode(sha256('runner-secret'),'hex'),'me',true),
           ('sys','System','ai','system','active','2025',NULL,NULL,false),
           ('system:propagation','HyperIdle','ai','system','active','2025',NULL,NULL,false);
         INSERT INTO teams(id,name,created_at,is_global) VALUES
           ('t','Team','2025',false),
           ('t_out','OutTeam','2025',false),
           ('me','SameIdTeam','2025',false);
         INSERT INTO user_teams(user_id,team_id) VALUES
           ('me','t'),
           ('other','t'),
           ('outsider','t_out'),
           ('runner','t');
         INSERT INTO threads(id,host_kind,host_id,initiator_id,participants,created_at,last_active_at) VALUES
           ('thr_pub','team','t','me','[\"me\",\"bot\"]','2025','2025'),
           ('thr_dm','dm','dm1','me','[\"me\",\"other\"]','2025','2025');
         INSERT INTO tasks(id,title,state,team_id,thread_id,created_at,updated_at) VALUES
           ('task1','Task 1','in_progress','t_out','thr_pub','2025','2025');
         INSERT INTO plugins(id,name,version,state,scope_kind,scope_team_id,source_kind,source_address,installed_at,updated_at) VALUES
           ('p1','p1','1.0.0','enabled','team','t','bundled','p1','2025','2025');
         INSERT INTO plugin_contributions(id,plugin_id,kind,entity_id,created_at) VALUES
           ('pc_doc_p1','p1','document','contrib','2025');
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
    let mut global = ws_connect(addr, "secret", &["documents"]).await;
    let edit =
        async |input: Value| support::action(addr, "edit_document", Some("secret"), input).await;
    // Auth: missing key => 401; deployment key => 403 no_person.
    assert_eq!(
        support::action(addr, "edit_document", None, json!({"title":"x"}))
            .await
            .0,
        401
    );
    let (st, no_person) = support::action(
        addr,
        "edit_document",
        Some("deployment"),
        json!({"title":"x"}),
    )
    .await;
    assert_eq!(st, 403);
    assert_eq!(no_person["problems"][0]["code"], "no_person");

    // Schema: Zod 4.6.7 counts code points for icon max(16), positive() emits >0 for version.
    let (st, ver_err) = edit(json!({"title":"x","version":0})).await;
    assert_eq!(st, 400);
    assert_eq!(
        ver_err["details"]["issues"],
        json!([{
            "origin":"number","code":"too_small","minimum":0,"inclusive":false,
            "path":["version"],"message":"Too small: expected number to be >0"
        }])
    );
    assert_eq!(
        edit(json!({"title":"x","icon":"🚲".repeat(17)})).await.0,
        400
    );
    let (st, icon_ok) = edit(json!({"id":"icon16","title":"Emoji","icon":"🚲".repeat(16)})).await;
    assert_eq!(st, 200, "{icon_ok}");
    assert_eq!(icon_ok["data"]["document"]["icon"], "🚲".repeat(16));
    assert_eq!(next_ws(&mut global).await["data"]["objectId"], "icon16");
    assert_eq!(
        edit(json!({})).await.1["problems"][0]["code"],
        "title_required"
    );
    let (status, body) =
        edit(json!({"id":"root","title":"Guide","body":"# Guide\n\nHello","scopeKind":"factory"}))
            .await;
    assert_eq!(status, 200, "{body}");
    let notice = next_ws(&mut global).await;
    assert_eq!(notice["kind"], "document.created");
    assert_eq!(notice["data"]["after"], Value::Null);
    assert_eq!(notice["data"]["objectId"], "root");
    let mut direct = ws_connect(addr, "secret", &["document:root"]).await;
    let mut other_direct = ws_connect(addr, "other-secret", &["document:root"]).await;
    let doc = &body["data"]["document"];
    assert_eq!(doc["body"], "Hello");
    assert_eq!(doc["readCount"], 0);
    assert_eq!(doc["version"], 1);
    assert_eq!(
        edit(json!({"id":"leaf","title":"Child","parent":{"kind":"document","id":"root","extra":true}}))
            .await
            .0,
        200
    );
    let mut other_leaf = ws_connect(addr, "other-secret", &["document:leaf"]).await;
    assert_eq!(
        edit(json!({"id":"root","parent":{"kind":"document","id":"leaf"}}))
            .await
            .1["problems"][0]["code"],
        "cycle"
    );
    let save = json!({"id":"root","version":1,"scopeKind":"user"});
    let (a, b) = tokio::join!(edit(save.clone()), edit(save));
    let (a, b) = if a.0 == 200 { (a, b) } else { (b, a) };
    assert_eq!(a.0, 200, "{a:?}");
    assert_eq!(b.1["problems"][0]["code"], "memory_scope_fixed");
    let changed = next_ws(&mut direct).await;
    assert_eq!(changed["data"]["after"]["scopeKind"], "user");
    assert_eq!(changed["data"]["before"]["scopeKind"], "factory");
    // Privacy: non-owner who was subscribed before narrowing gets no private content on document:<id>.
    assert_eq!(
        next_ws(&mut other_direct).await,
        json!({"type":"update","topic":"document:root"})
    );
    assert_eq!(
        next_ws(&mut other_leaf).await,
        json!({"type":"update","topic":"document:leaf"})
    );
    expect_no_ws(&mut other_direct).await;
    expect_no_ws(&mut other_leaf).await;
    for id in ["leaf", "root", "leaf"] {
        let notice = next_ws(&mut global).await;
        assert_eq!(notice["data"]["objectId"], id);
        assert_eq!(notice["data"]["before"], Value::Null);
        assert_eq!(notice["data"]["after"], Value::Null);
    }
    let child = &a.1["data"]["children"][0];
    assert_eq!(child["scopeId"], "me");
    assert_eq!(child["version"], 2);
    assert_eq!(
        support::action(
            addr,
            "edit_document",
            Some("other-secret"),
            json!({"id":"leaf","title":"mine"})
        )
        .await
        .1["problems"][0]["code"],
        "not_found"
    );
    assert_eq!(
        support::action(
            addr,
            "edit_document",
            Some("other-secret"),
            json!({"title":"Sneaky","parent":{"kind":"document","id":"leaf"}})
        )
        .await
        .1["problems"][0]["code"],
        "forbidden_parent"
    );
    // Cascade audit keeps both scopeKind and scopeId even when child.scopeId == narrowed owner.
    assert_eq!(
        edit(json!({"id":"c_root","title":"CRoot","scopeKind":"factory"}))
            .await
            .0,
        200
    );
    assert_eq!(
        edit(json!({"id":"c_child","title":"CChild","scopeKind":"team","scopeId":"me","slot":"skill","parent":{"kind":"document","id":"c_root"}}))
            .await
            .0,
        200
    );
    let mut c_child_ws = ws_connect(addr, "secret", &["document:c_child"]).await;
    // A child in a named place is narrowed too, and stays in its place.
    let (status, narrowed) = edit(json!({"id":"c_root","scopeKind":"user"})).await;
    assert_eq!(status, 200, "{narrowed}");
    assert_eq!(narrowed["data"]["children"][0]["slot"], "skill");
    let c_evt = next_ws(&mut c_child_ws).await;
    assert_eq!(
        c_evt["data"]["before"],
        json!({"id":"c_child","scopeKind":"team","scopeId":"me"})
    );
    assert_eq!(
        c_evt["data"]["after"],
        json!({"id":"c_child","scopeKind":"user","scopeId":"me"})
    );
    for _ in 0..4 {
        let _ = next_ws(&mut global).await;
    }

    // X-HyperIdle-Run: human ignored, missing sessionId ignored, duplicate headers ignored,
    // valid agent header stamps task/thread and task team fallback.
    let run_hdr = r#"{"sessionId":"s1","taskId":"task1","threadId":"thr_pub"}"#;
    let (st, body) = support::raw_path(
        addr,
        "POST",
        "/api/actions/edit_document",
        &[
            ("Content-Type", "application/json"),
            ("X-API-Key", "secret"),
            ("X-HyperIdle-Run", run_hdr),
        ],
        &json!({"as":"artifact","title":"Human Art"}).to_string(),
    )
    .await;
    assert_eq!(st, 422);
    assert_eq!(body["problems"][0]["code"], "artifact_no_parent");
    let (st, body) = support::raw_path(
        addr,
        "POST",
        "/api/actions/edit_document",
        &[
            ("Content-Type", "application/json"),
            ("X-API-Key", "bot-secret"),
            ("X-HyperIdle-Run", r#"{"sessionId":"","taskId":"task1"}"#),
        ],
        &json!({"as":"artifact","title":"Empty Sess"}).to_string(),
    )
    .await;
    assert_eq!(st, 422);
    assert_eq!(body["problems"][0]["code"], "artifact_no_parent");
    let (st, body) = support::raw_path(
        addr,
        "POST",
        "/api/actions/edit_document",
        &[
            ("Content-Type", "application/json"),
            ("X-API-Key", "bot-secret"),
            ("X-HyperIdle-Run", run_hdr),
            ("X-HyperIdle-Run", run_hdr),
        ],
        &json!({"as":"artifact","title":"Dup Header"}).to_string(),
    )
    .await;
    assert_eq!(st, 422);
    assert_eq!(body["problems"][0]["code"], "artifact_no_parent");
    let (st, body) = support::raw_path(
        addr,
        "POST",
        "/api/actions/edit_document",
        &[
            ("Content-Type", "application/json"),
            ("X-API-Key", "bot-secret"),
            ("X-HyperIdle-Run", run_hdr),
        ],
        &json!({"id":"art1","as":"artifact","title":"Bot Art"}).to_string(),
    )
    .await;
    assert_eq!(st, 200, "{body}");
    assert_eq!(body["data"]["document"]["parentKind"], "task");
    assert_eq!(body["data"]["document"]["parentId"], "task1");
    assert_eq!(body["data"]["document"]["scopeKind"], "team");
    assert_eq!(body["data"]["document"]["scopeId"], "t_out");
    assert_eq!(next_ws(&mut global).await["data"]["objectId"], "art1");
    // Invisible thread parent via run header => parent_not_found.
    let (st, body) = support::raw_path(
        addr,
        "POST",
        "/api/actions/edit_document",
        &[
            ("Content-Type", "application/json"),
            ("X-API-Key", "bot-secret"),
            (
                "X-HyperIdle-Run",
                r#"{"sessionId":"s1","threadId":"thr_dm"}"#,
            ),
        ],
        &json!({"as":"artifact","title":"Hidden Thread Art"}).to_string(),
    )
    .await;
    assert_eq!(st, 422);
    assert_eq!(body["problems"][0]["code"], "parent_not_found");

    // Memory scope: named agent => user (owner sees/edits, stranger gets not_found);
    // run user => discipline -> factory, no discipline -> team.
    let (st, mem) = support::action(
        addr,
        "edit_document",
        Some("bot-secret"),
        json!({"id":"bot_mem","as":"memory","title":"Bot Note","discipline":"eng"}),
    )
    .await;
    assert_eq!(st, 200, "{mem}");
    assert_eq!(mem["data"]["document"]["scopeKind"], "user");
    assert_eq!(mem["data"]["document"]["scopeId"], "bot");
    assert_eq!(
        edit(json!({"id":"bot_mem","body":"Owner edit"})).await.0,
        200
    );
    assert_eq!(
        support::action(
            addr,
            "edit_document",
            Some("other-secret"),
            json!({"id":"bot_mem","body":"Nope"})
        )
        .await
        .1["problems"][0]["code"],
        "not_found"
    );
    let (st, r_disc) = support::action(
        addr,
        "edit_document",
        Some("runner-secret"),
        json!({"id":"run_disc","as":"memory","title":"FE","discipline":"frontend"}),
    )
    .await;
    assert_eq!(st, 200, "{r_disc}");
    assert_eq!(r_disc["data"]["document"]["scopeKind"], "factory");
    assert_eq!(r_disc["data"]["document"]["scopeId"], Value::Null);
    let (st, r_team) = support::action(
        addr,
        "edit_document",
        Some("runner-secret"),
        json!({"id":"run_team","as":"memory","title":"Team note"}),
    )
    .await;
    assert_eq!(st, 200, "{r_team}");
    assert_eq!(r_team["data"]["document"]["scopeKind"], "team");
    assert_eq!(r_team["data"]["document"]["scopeId"], "t");
    for _ in 0..4 {
        let _ = next_ws(&mut global).await;
    }

    // Plugin contribution detachment on body change only (not title-only or repeated-H1 no-op).
    assert_eq!(
        edit(json!({"id":"contrib","title":"Plugin","body":"v1"}))
            .await
            .0,
        200
    );
    assert_eq!(next_ws(&mut global).await["data"]["objectId"], "contrib");
    db.read()
        .await
        .execute("UPDATE plugin_contributions SET detached_at=NULL, detached_by=NULL WHERE entity_id='contrib'", &[])
        .await
        .unwrap();
    assert_eq!(edit(json!({"id":"contrib","title":"Plugin2"})).await.0, 200);
    assert_eq!(next_ws(&mut global).await["data"]["objectId"], "contrib");
    assert_eq!(
        edit(json!({"id":"contrib","body":"# Plugin2\n\nv1"}))
            .await
            .0,
        200
    );
    assert_eq!(next_ws(&mut global).await["data"]["objectId"], "contrib");
    let detached: Option<String> = db
        .read()
        .await
        .query_one(
            "SELECT detached_by FROM plugin_contributions WHERE entity_id='contrib'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(detached, None);
    assert_eq!(edit(json!({"id":"contrib","body":"v2"})).await.0, 200);
    assert_eq!(next_ws(&mut global).await["data"]["objectId"], "contrib");
    let detached: Option<String> = db
        .read()
        .await
        .query_one(
            "SELECT detached_by FROM plugin_contributions WHERE entity_id='contrib'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(detached.as_deref(), Some("me"));

    let rename = json!({"id":"leaf","version":2,"title":"Final"});
    let (a, b) = tokio::join!(edit(rename.clone()), edit(rename));
    let (a, b) = if a.0 == 200 { (a, b) } else { (b, a) };
    assert_eq!(a.1["data"]["document"]["version"], 3);
    assert_eq!(b.1["problems"][0]["code"], "stale");
    assert_eq!(next_ws(&mut global).await["data"]["objectId"], "leaf");
    let changes_before: i64 = db
        .read()
        .await
        .query_one("SELECT count(*) FROM changes WHERE object='document'", &[])
        .await
        .unwrap()
        .get(0);
    db.read()
        .await
        .execute("UPDATE plugin_contributions SET detached_at=NULL, detached_by=NULL WHERE entity_id='contrib'", &[])
        .await
        .unwrap();
    db.read().await.batch_execute("ALTER TABLE changes ADD CONSTRAINT simulate_failure CHECK(object <> 'document') NOT VALID").await.unwrap();
    assert_eq!(
        edit(json!({"id":"contrib","title":"Lost","body":"lost"}))
            .await
            .0,
        500
    );
    expect_no_ws(&mut global).await;
    expect_no_ws(&mut direct).await;
    let db = db.read().await;
    let r=db.query_one("SELECT title,body,version,(SELECT detached_by FROM plugin_contributions WHERE entity_id='contrib'),(SELECT count(*) FROM changes WHERE object='document') FROM documents WHERE id='contrib'",&[]).await.unwrap();
    assert_eq!(r.get::<_, &str>(0), "Plugin2");
    assert_eq!(r.get::<_, &str>(1), "v2");
    assert_eq!(r.get::<_, i32>(2), 4);
    assert_eq!(r.get::<_, Option<&str>>(3), None);
    assert_eq!(r.get::<_, i64>(4), changes_before);
    server.abort();
}
