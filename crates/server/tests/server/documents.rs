use crate::support;
use serde_json::{Value, json};
use tokio::net::TcpListener;
#[test]
#[ignore = "requires disposable PostgreSQL"]
fn document_reads() {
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
    let driver = tokio::spawn(async move {
        if let Err(error) = conn.await {
            eprintln!("document database connection ended: {error:?}");
        }
    });
    let schema_cols: i64 = db
        .query_one(
            "SELECT count(*) FROM information_schema.columns WHERE table_schema='public' AND table_name='documents' AND column_name<>'fts_vector'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    db.batch_execute(
        "SET search_path=public;
         INSERT INTO users(id,name,kind,role,status,created_at,key_hash,owner_user_id,discipline) VALUES
           ('me','Me','human','member','active','2025',encode(sha256('secret'),'hex'),NULL,NULL),
           ('bot','Bot','ai','member','active','2025',encode(sha256('bot-secret'),'hex'),'me','eng'),
           ('other','Other','human','member','active','2025',encode(sha256('other-secret'),'hex'),NULL,NULL),
           ('outsider','Outsider','human','member','active','2025',encode(sha256('outsider-secret'),'hex'),NULL,NULL),
           ('sys','System','ai','system','active','2025',NULL,NULL,NULL),
           ('system:propagation','HyperIdle','ai','system','active','2025',NULL,NULL,NULL);
         INSERT INTO teams(id,name,created_at,is_global) VALUES
           ('t','Team','2025',false),
           ('t_out','OutTeam','2025',false);
         INSERT INTO user_teams(user_id,team_id) VALUES
           ('me','t'),
           ('me','t_out'),
           ('other','t'),
           ('outsider','t_out');
         CREATE OR REPLACE FUNCTION fail_marked_update() RETURNS trigger AS $$
         BEGIN
           IF NEW.id = 'bump_fail' AND NEW.read_count <> OLD.read_count THEN
             RAISE EXCEPTION 'simulated update failure';
           END IF;
           RETURN NEW;
         END;
         $$ LANGUAGE plpgsql;
         CREATE TRIGGER block_bump_fail BEFORE UPDATE ON documents
           FOR EACH ROW EXECUTE FUNCTION fail_marked_update();",
    )
    .await
    .unwrap();
    let db = std::sync::Arc::new(tokio::sync::RwLock::new(db));
    let app = hyperidle_server::router(hyperidle_server::Inbox::new(db.clone()), "deployment", "1")
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    db.read().await.batch_execute("INSERT INTO documents(id,title,body,format,status,updated_by,created_at,updated_at,scope_kind,scope_id,parent_kind,parent_id,slot,discipline,confidence,meta)
SELECT id,id,'body','markdown',status,'me','2025','2025-01-01T00:00:00.000Z',scope,owner,parent_kind,parent,slot,discipline,confidence,meta FROM (VALUES
('root','factory',null,null,null,'ordinary',null,'active',null,null),
('private','user','other','document','root','ordinary',null,'active',null,null),
('visible','team','t','document','private','ordinary',null,'proposed',null,null),
('leaf','factory',null,'document','visible','ordinary',null,'active',null,null),
('own','user','me',null,null,'ordinary',null,'active',null,null),
('bot_priv','user','bot',null,null,'ordinary',null,'active',null,null),
('bump_fail','user','me',null,null,'ordinary',null,'active',null,null),
('off','factory',null,null,null,'ordinary','QA','active',null,null),
('old','factory',null,null,null,'ordinary',null,'archived',null,null),
('guide','factory',null,null,null,'rule',null,'active',null,null),
('draft_skill','factory',null,null,null,'skill',null,'proposed',null,null),
('wf_prompt','factory',null,'workflow','wf1','prompt',null,'active',null,null),
('about','user','other','agent','other','agent_file',null,'active',null,null),
('about_ai','user','bot','agent','bot','agent_file',null,'active',null,null),
('tagged','factory',null,null,null,'ordinary',null,'active','0.95','{\"tags\":[\"needle\"]}'),
('team_out_doc','team','t_out',null,null,'ordinary',null,'active',null,null)
) v(id,scope,owner,parent_kind,parent,slot,discipline,status,confidence,meta);
INSERT INTO follows(id,user_id,event,object_id,paused,created_at,updated_at) VALUES
  ('f1','me','document.changed','visible',false,'2025','2025'),
  ('f2','other','document.changed','visible',false,'2025','2025'),
  ('f3','other','document.created','visible',true,'2025','2025'),
  ('f4','outsider','document.changed','visible',false,'2025','2025');").await.unwrap();
    let call =
        async |name: &str, input: Value| support::action(addr, name, Some("secret"), input).await;
    let open = async |id: &str| call("open_document", json!({"id":id})).await;

    // Visibility, exact 422 shape, and validation on open_document.
    assert_eq!(
        open("private").await,
        (
            422,
            json!({"ok":false,"problems":[{"code":"not_found","message":"Document private not found"}]})
        )
    );
    assert_eq!(open("").await.0, 400);
    assert_eq!(
        call("open_document", json!({"id":"root","extra":true}))
            .await
            .0,
        400
    );

    // Owner sees owned agent's private doc; outsider sees team doc.
    assert_eq!(open("bot_priv").await.0, 200);
    assert_eq!(
        support::action(
            addr,
            "open_document",
            Some("outsider-secret"),
            json!({"id":"visible"})
        )
        .await
        .0,
        200
    );

    // Read count bump, followers (distinct excluding actor), scopeName, ancestors cut, children, projection parity.
    let (st, v) = open("visible").await;
    assert_eq!(st, 200, "{v}");
    let v = &v["data"];
    assert_eq!(
        v["document"].as_object().unwrap().len(),
        schema_cols as usize + 1
    );
    assert_eq!(v["document"]["readCount"], 2);
    assert!(v["document"]["lastReadAt"].is_string());
    assert_eq!(v["document"]["version"], 1);
    assert_eq!(v["document"]["updatedAt"], "2025-01-01T00:00:00.000Z");
    assert_eq!(v["scopeName"], "Team");
    assert_eq!(v["followers"], 2);
    assert_eq!(v["ancestors"], json!([]));
    assert_eq!(v["children"][0]["id"], "leaf");
    assert_eq!(
        db.read()
            .await
            .query_one("SELECT count(*) FROM changes", &[])
            .await
            .unwrap()
            .get::<_, i64>(0),
        0
    );
    assert_eq!(
        open("leaf").await.1["data"]["ancestors"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    // Read-count UPDATE failure is swallowed: open_document still succeeds with readCount=0.
    let (st, bf) = open("bump_fail").await;
    assert_eq!(st, 200, "{bf}");
    assert_eq!(bf["data"]["document"]["readCount"], 0);
    assert_eq!(bf["data"]["document"]["lastReadAt"], Value::Null);
    assert_eq!(bf["data"]["scopeName"], "Me");

    // Invariant errors (422) and strict/non-strict input validation (400).
    for (body, codes) in [
        (
            json!({"as":"artifact"}),
            vec!["artifact_search_needs_parent"],
        ),
        (
            json!({"as":"artifact","forSession":{"about":"x"}}),
            vec!["artifact_search_needs_parent"],
        ),
        (
            json!({"parent":{"kind":"document"}}),
            vec!["parent_needs_id"],
        ),
        (
            json!({"parent":{"kind":"document","id":"a","ids":["b"]}}),
            vec!["parent_needs_id"],
        ),
        (
            json!({"inTree":true,"parent":{"kind":"document","id":"a"}}),
            vec!["two_shapes"],
        ),
    ] {
        let (st, err) = call("search_documents", body).await;
        assert_eq!(st, 422, "{err}");
        let got: Vec<_> = err["problems"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["code"].as_str().unwrap())
            .collect();
        assert_eq!(got, codes);
    }
    assert_eq!(
        call(
            "search_documents",
            json!({"inTree":false,"parent":{"kind":"document","id":"visible","extra":1}})
        )
        .await
        .1["data"][0]["id"],
        "leaf"
    );
    assert_eq!(
        call("search_documents", json!({"ids":[]})).await.1["data"],
        json!([])
    );

    // Float-formatted JSON integers for limit/offset work over HTTP.
    let (st, paged) = call(
        "search_documents",
        json!({"ids":["root","visible","leaf"],"sort":"most_read","limit":1.0,"offset":1.0}),
    )
    .await;
    assert_eq!(st, 200, "{paged}");
    assert_eq!(paged["data"].as_array().unwrap().len(), 1);
    assert_eq!(paged["data"][0]["id"], "leaf");

    // forSession: scoring (meta.tags + confidence), multi-team min(team_id)='t' default,
    // ignores other valid filters, excludes draft_skill/wf_prompt/ai-in-people/archived/other-team,
    // cuts parentChain at private ancestor, returns pre-bump sessionUseCount and bumps once.
    let (st, v) = call(
        "search_documents",
        json!({
            "status":"archived",
            "limit":1,
            "forSession":{"about":"needle","people":["other","other","bot"]}
        }),
    )
    .await;
    assert_eq!(st, 200, "{v}");
    let rows = v["data"].as_array().unwrap();
    assert_eq!(
        rows.iter()
            .map(|r| r["id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        [
            "tagged",
            "leaf",
            "root",
            "visible",
            "bump_fail",
            "own",
            "guide",
            "about"
        ]
    );
    assert_eq!(
        rows[1]["parentChain"],
        json!([{"id":"visible","title":"visible","scopeKind":"team","version":1}])
    );
    assert_eq!(rows[6]["parentChain"], json!([]));
    assert_eq!(rows[7]["parentChain"], json!([]));
    assert_eq!(rows[0]["sessionUseCount"], 0);

    // Explicit teamId override loads t_out instead of t.
    let (st, tout) = call(
        "search_documents",
        json!({"forSession":{"about":"","teamId":"t_out"}}),
    )
    .await;
    assert_eq!(st, 200, "{tout}");
    let tout_ids: Vec<_> = tout["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_str().unwrap())
        .collect();
    assert!(tout_ids.contains(&"team_out_doc"));
    assert!(!tout_ids.contains(&"visible"));

    // Regular search never bumps readCount and reflects bumped sessionUseCount.
    let (st, v) = call("search_documents", json!({"ids":["visible","private"]})).await;
    assert_eq!(st, 200);
    assert_eq!(v["data"].as_array().unwrap().len(), 1);
    assert_eq!(v["data"][0]["sessionUseCount"], 1);
    assert_eq!(v["data"][0]["readCount"], 2);
    assert_eq!(
        db.read()
            .await
            .query_one(
                "SELECT sum(read_count+session_use_count) FROM documents WHERE id IN ('private','old','off','draft_skill','wf_prompt','about_ai')",
                &[]
            )
            .await
            .unwrap()
            .get::<_, i64>(0),
        0
    );

    // An edit leaves the usage counts as they were.
    let (st, v) = call("edit_document", json!({"id":"visible","body":"rewritten"})).await;
    assert_eq!(st, 200, "{v}");
    let doc = &v["data"]["document"];
    assert_eq!(
        (&doc["readCount"], &doc["sessionUseCount"]),
        (&json!(2), &json!(1))
    );

    // Cycle safety and depth-32 cap in ancestors.
    db.read()
        .await
        .batch_execute(
            "INSERT INTO documents(id,title,body,format,status,updated_by,created_at,updated_at,scope_kind,parent_kind,parent_id,slot) VALUES
               ('cyc_a','cyc_a','','markdown','active','me','2025','2025-01-01T00:00:00.000Z','factory','document','cyc_b','ordinary'),
               ('cyc_b','cyc_b','','markdown','active','me','2025','2025-01-01T00:00:00.000Z','factory','document','cyc_a','ordinary');
             INSERT INTO documents(id,title,body,format,status,updated_by,created_at,updated_at,scope_kind,parent_kind,parent_id,slot)
               SELECT 'd_'||lpad(i::text,2,'0'), 'd_'||lpad(i::text,2,'0'), '', 'markdown', 'active', 'me', '2025', '2025-01-01T00:00:00.000Z', 'factory',
                      CASE WHEN i=0 THEN NULL ELSE 'document' END,
                      CASE WHEN i=0 THEN NULL ELSE 'd_'||lpad((i-1)::text,2,'0') END,
                      'ordinary'
               FROM generate_series(0,33) i;",
        )
        .await
        .unwrap();
    let cyc = open("cyc_a").await.1["data"]["ancestors"].clone();
    assert_eq!(cyc.as_array().unwrap().len(), 1);
    assert_eq!(cyc[0]["id"], "cyc_b");
    let deep = open("d_33").await.1["data"]["ancestors"].clone();
    let deep = deep.as_array().unwrap();
    assert_eq!(deep.len(), 32);
    assert_eq!(
        (&deep[0]["id"], &deep[31]["id"]),
        (&json!("d_01"), &json!("d_32"))
    );

    // Concurrent row update from another DB connection must not abort forSession with 500.
    let (mut db2, conn2) = url
        .parse::<tokio_postgres::Config>()
        .unwrap()
        .dbname(schema)
        .connect(tokio_postgres::NoTls)
        .await
        .unwrap();
    tokio::spawn(conn2);
    let (db3, conn3) = url
        .parse::<tokio_postgres::Config>()
        .unwrap()
        .dbname(schema)
        .connect(tokio_postgres::NoTls)
        .await
        .unwrap();
    tokio::spawn(conn3);
    let tx2 = db2.transaction().await.unwrap();
    let blocker: i32 = tx2
        .query_one(
            "SELECT pg_backend_pid() FROM documents WHERE id='root' FOR UPDATE",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    let in_flight = tokio::spawn(async move {
        support::action(
            addr,
            "search_documents",
            Some("secret"),
            json!({"forSession":{"about":""}}),
        )
        .await
    });
    let mut blocked = false;
    for _ in 0..100 {
        let waiting: i64 = db3
            .query_one("SELECT count(*) FROM pg_stat_activity WHERE datname=current_database() AND $1=ANY(pg_blocking_pids(pid))", &[&blocker])
            .await
            .unwrap()
            .get(0);
        if waiting > 0 {
            blocked = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(blocked, "expected forSession UPDATE to wait on root lock");
    tx2.execute(
        "UPDATE documents SET read_count=read_count+1 WHERE id='root'",
        &[],
    )
    .await
    .unwrap();
    tx2.commit().await.unwrap();
    let (st, v) = in_flight.await.unwrap();
    assert_eq!(st, 200, "{v}");

    // HTTP contract: 401, 403 deployment key (400 before 403), malformed JSON, missing CT, charset, 404 GET, 500 DB loss.
    assert_eq!(
        support::action(addr, "search_documents", None, json!({}))
            .await
            .0,
        401
    );
    assert_eq!(
        support::action(addr, "open_document", None, json!({"id":"root"}))
            .await
            .0,
        401
    );
    let (st, nobody) =
        support::action(addr, "search_documents", Some("deployment"), json!({})).await;
    assert_eq!(
        (st, nobody["problems"][0]["code"].as_str()),
        (403, Some("no_person"))
    );
    assert_eq!(
        support::action(
            addr,
            "search_documents",
            Some("deployment"),
            json!({"limit":0})
        )
        .await
        .0,
        400
    );
    let (st, nobody_open) = support::action(
        addr,
        "open_document",
        Some("deployment"),
        json!({"id":"root"}),
    )
    .await;
    assert_eq!(
        (st, nobody_open["problems"][0]["code"].as_str()),
        (403, Some("no_person"))
    );
    assert_eq!(
        support::action(addr, "open_document", Some("deployment"), json!({}))
            .await
            .0,
        400
    );
    assert_eq!(
        support::raw_path(
            addr,
            "POST",
            "/api/actions/search_documents",
            &[("X-API-Key", "secret")],
            ""
        )
        .await
        .0,
        200
    );
    assert_eq!(
        support::raw_path(
            addr,
            "POST",
            "/api/actions/open_document",
            &[("X-API-Key", "secret")],
            ""
        )
        .await
        .0,
        400
    );
    assert_eq!(
        support::raw_path(
            addr,
            "POST",
            "/api/actions/search_documents",
            &[
                ("Content-Type", "application/json; charset=utf-8"),
                ("X-API-Key", "secret")
            ],
            "{bad"
        )
        .await
        .0,
        500
    );
    assert_eq!(
        support::raw_path(
            addr,
            "GET",
            "/api/actions/open_document",
            &[("X-API-Key", "secret")],
            ""
        )
        .await
        .0,
        404
    );

    db.read()
        .await
        .execute(
            "UPDATE documents SET body=repeat('x', 9*1024*1024) WHERE id='visible'",
            &[],
        )
        .await
        .unwrap();
    let (status, titles) = support::raw_path(
        addr,
        "POST",
        "/api/actions/search_documents",
        &[
            ("X-API-Key", "secret"),
            ("Content-Type", "application/json"),
            ("X-HyperIdle-Document-View", "titles"),
        ],
        r#"{"ids":["visible","private"]}"#,
    )
    .await;
    assert_eq!(status, 200);
    assert!(titles.to_string().len() < 512);
    assert_eq!(titles["data"], json!([{"id":"visible","title":"visible"}]));
    let (status, full) = call("search_documents", json!({"ids":["visible","private"]})).await;
    assert_eq!(status, 200);
    assert_eq!(
        full["data"][0]["body"].as_str().unwrap().len(),
        9 * 1024 * 1024
    );
    let (status, session) = support::raw_path(
        addr,
        "POST",
        "/api/actions/search_documents",
        &[
            ("X-API-Key", "secret"),
            ("Content-Type", "application/json"),
            ("X-HyperIdle-Document-View", "titles"),
        ],
        r#"{"forSession":{"about":""}}"#,
    )
    .await;
    assert_eq!(status, 200);
    let visible = session["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == "visible")
        .unwrap();
    assert_eq!(visible["body"].as_str().unwrap().len(), 9 * 1024 * 1024);
    assert!(visible["parentChain"].is_array());

    // A scope whose team or person is gone is named by its kind, never by the id.
    db.read().await.batch_execute(
        "INSERT INTO documents(id,title,body,format,status,updated_by,created_at,updated_at,scope_kind,scope_id,parent_kind,parent_id,slot)
           VALUES('orphan_team','o','b','markdown','active','me','2025','2025','team','gone-team',NULL,NULL,'ordinary'),
                 ('orphan_user','o','b','markdown','active','me','2025','2025','user',NULL,'agent','gone','agent_file');
         INSERT INTO threads(id,participants,created_at,host_kind,host_id,initiator_id,last_active_at)
           VALUES('talk','[\"me\"]','2025','user','me','me','2025');",
    )
    .await
    .unwrap();
    let (status, answer) = open("orphan_team").await;
    assert_eq!(answer["data"]["scopeName"], "Team", "{status} {answer}");
    let (status, answer) = open("orphan_user").await;
    assert_eq!(answer["data"]["scopeName"], "Private", "{status} {answer}");
    let (status, answer) = open("root").await;
    assert_eq!(answer["data"]["scopeName"], "Factory", "{status} {answer}");

    // A copy put into a conversation stays as it was when its source is rewritten.
    let write = async |input: Value| {
        let (status, answer) = call("edit_document", input).await;
        assert_eq!(status, 200, "{answer}");
        answer["data"]["document"].clone()
    };
    let source = write(json!({"title":"Source","body":"Original","scopeKind":"factory"})).await;
    let attached = write(
        json!({"title":"Block","body":"Original","scopeKind":"factory",
        "parent":{"kind":"thread","id":"talk"}}),
    )
    .await;
    write(json!({"id":source["id"],"body":"Rewritten","version":source["version"]})).await;
    let after = open(attached["id"].as_str().unwrap()).await.1["data"]["document"].clone();
    assert_eq!(
        (&after["body"], &after["version"]),
        (&json!("Original"), &json!(1))
    );

    driver.abort();
    let _ = driver.await;
    assert_eq!(
        call("search_documents", json!({})).await,
        (
            500,
            json!({"error":"Internal server error","code":"INTERNAL_ERROR"})
        )
    );
    assert_eq!(
        open("root").await,
        (
            500,
            json!({"error":"Internal server error","code":"INTERNAL_ERROR"})
        )
    );

    server.abort();
}
