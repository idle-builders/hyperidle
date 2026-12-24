mod support;
use serde_json::{Value, json};
use tokio::net::TcpListener;
#[test]
#[ignore = "requires disposable PostgreSQL"]
fn message_reads() {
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
    db.read().await.batch_execute(r#"INSERT INTO threads(id,participants,created_at,host_kind,host_id,initiator_id,last_active_at,title) VALUES('t','["me","other"]','2025','user','me','me','2025','Notes'),('hidden','["other"]','2025','user','other','other','2025',NULL);
 INSERT INTO messages(id,sender_id,thread_id,created_at,type,payload,client_key)
 SELECT id,CASE WHEN id='b' THEN 'other' ELSE 'me' END,'t','2025-01-01T00:00:00.000Z','plain','{"text":"Hi"}','client-'||id FROM unnest(array['a','b','c','d','e','f']) id;
 UPDATE messages SET payload=json_build_object('text',repeat('x',2047)||'😀','huddle','h')::text WHERE id='a';
 UPDATE messages SET payload='{"text":"hidden","redacted":true}' WHERE id='b';
 UPDATE messages SET type='questionnaire',payload='{"question":"Which?"}',resolved_at='2025' WHERE id='c';
 UPDATE messages SET type='answer',payload='{"resolvesMessageId":"c","option":"A"}' WHERE id='d';
 UPDATE messages SET payload='{"format":"html","text":"private body"}' WHERE id='e';
 UPDATE messages SET deleted_at='2025' WHERE id='f';"#).await.unwrap();
    assert_eq!(
        support::action(addr, "read_message", Some("secret"), json!({}))
            .await
            .0,
        404
    );
    let call = async |name: &str, input: Value| {
        support::raw_path(
            addr,
            "POST",
            &format!("/api/reads/{name}"),
            &[
                ("Content-Type", "application/json"),
                ("X-API-Key", "secret"),
            ],
            &input.to_string(),
        )
        .await
    };
    let page = async |input: Value| call("read_thread_window", input).await;
    let anchor = json!({"id":"pin","review":"r","part":"p","label":"Save","spot":{"kind":"element","selector":"#save"}});
    db.read().await.execute("UPDATE messages SET payload=(payload::jsonb || jsonb_build_object('anchor',$1::text::jsonb))::text WHERE id IN ('a','b','e')",&[&anchor.to_string()]).await.unwrap();
    db.read().await.execute(
        r##"INSERT INTO messages(id,sender_id,thread_id,created_at,type,payload,client_key) VALUES
          ('bad-anchor-blank','me','t','2024-12-31T00:00:01.000Z','plain','{"text":"blank","anchor":{"id":"p1","review":"r","part":"p","label":"Save","spot":{"kind":"element","selector":"   "}}}','client-bad-blank'),
          ('bad-anchor-ctrl','me','t','2024-12-31T00:00:02.000Z','plain','{"text":"ctrl","anchor":{"id":"p2","review":"r","part":"p","label":"Save\nnow","spot":{"kind":"element","selector":"#ok"}}}','client-bad-ctrl'),
          ('bad-anchor-line','me','t','2024-12-31T00:00:03.000Z','plain','{"text":"line","anchor":{"id":"p3","review":"r","part":"p","label":"L1","spot":{"kind":"line","file":"a.rs","line":1}}}','client-bad-line')"##,
        &[],
    ).await.unwrap();
    let msg = async |input: Value| call("read_message", input).await;
    db.read().await.execute(r#"UPDATE messages SET payload=(payload::jsonb || '{"change":{"from":"Old","to":"New"},"refs":[{"kind":"mention","sourceText":"@Maya","id":"hidden"},{"kind":"document","sourceText":"@Doc"}]}'::jsonb)::text WHERE id IN ('a','b','e')"#, &[]).await.unwrap();
    let (st, v) = page(json!({"id":"t","around":"c","limit":3})).await;
    assert_eq!(st, 200, "{v}");
    let data = &v["data"];
    assert_eq!(data["thread"]["computedTitle"], "Notes");
    assert_eq!(data["rows"][0]["id"], "d");
    assert_eq!(data["rows"][1]["id"], "c");
    assert_eq!(data["rows"][2]["payload"], json!({"redacted":true}));
    assert!(data["rows"][2].get("clientKey").is_none());
    assert_eq!(data["headMessageId"], "e");
    let older = page(json!({"id":"t","before":data["older"]})).await.1;
    assert_eq!(
        older["data"]["rows"][0]["payload"]["text"]
            .as_str()
            .unwrap()
            .len(),
        2047
    );
    assert_eq!(
        older["data"]["rows"][0]["payload"]["refs"],
        json!([{"kind":"mention","sourceText":"@Maya"}])
    );
    assert_eq!(older["data"]["rows"][0]["payload"]["anchor"], anchor);
    assert_eq!(older["data"]["rows"][0]["payload"]["huddle"], "h");
    assert_eq!(older["data"]["rows"][0]["truncated"], true);
    assert_eq!(older["data"]["rows"][0]["hasChange"], true);
    assert!(older["data"]["rows"][0]["payload"].get("change").is_none());
    assert!(data["rows"][2].get("hasChange").is_none());
    let (_, proposal) = msg(json!({"threadId":"t","messageId":"a"})).await;
    assert_eq!(
        proposal["data"]["message"]["payload"]["change"],
        json!({"from":"Old","to":"New"})
    );
    let newer = page(json!({"id":"t","after":data["newer"]})).await.1;
    assert_eq!(
        newer["data"]["rows"][0]["payload"],
        json!({"text":"HTML message","format":"html"})
    );
    assert_eq!(
        page(json!({"id":"t","around":"f"})).await.1["problems"][0]["code"],
        "anchor_missing"
    );
    assert_eq!(page(json!({"id":"hidden"})).await.0, 422);
    assert_eq!(page(json!({"id":"t","limit":81})).await.0, 400);
    db.read().await.batch_execute(r#"UPDATE messages SET type='verdict',payload='{"decision":"reject","resolvesMessageId":"c","note":"Fix date","extra":"private"}' WHERE id='d';"#).await.unwrap();
    let verdict = async || {
        page(json!({"id":"t","around":"d","limit":1})).await.1["data"]["rows"][0]["payload"].clone()
    };
    assert_eq!(
        verdict().await,
        json!({"text":"Fix date","decision":"reject","resolvesMessageId":"c"})
    );
    db.read().await.batch_execute(r#"UPDATE messages SET payload='{"decision":"approve","resolvesMessageId":"c"}' WHERE id='d';"#).await.unwrap();
    assert_eq!(verdict().await["decision"], "approve");
    db.read().await.batch_execute(r#"UPDATE messages SET payload='{"redacted":true,"decision":"approve","resolvesMessageId":"c"}' WHERE id='d';"#).await.unwrap();
    assert_eq!(verdict().await, json!({"redacted":true}));
    db.read().await.batch_execute(r#"UPDATE messages SET redacted_at='2025',payload='{"decision":"reject","resolvesMessageId":"c","note":"private"}' WHERE id='d';"#).await.unwrap();
    assert_eq!(verdict().await, json!({"redacted":true}));
    db.read().await.batch_execute(r#"UPDATE messages SET redacted_at=NULL,payload='{"decision":"private","resolvesMessageId":"c","note":"Hm"}' WHERE id='d';"#).await.unwrap();
    assert_eq!(verdict().await, json!({"text":"Hm"}));
    db.read().await.batch_execute(r#"UPDATE messages SET type='answer',payload='{"resolvesMessageId":"c","option":"A"}' WHERE id='d';"#).await.unwrap();
    let (_, full) = msg(json!({"threadId":"t","messageId":"e"})).await;
    assert_eq!(full["data"]["message"]["payload"]["text"], "private body");
    assert_eq!(full["data"]["message"]["payload"]["format"], "html");
    assert_eq!(msg(json!({"threadId":"t","messageId":"f"})).await.0, 422);
    assert_eq!(
        msg(json!({"threadId":"t","clientKey":"client-b"})).await.1["data"],
        json!({"message":null})
    );
    assert_eq!(
        msg(json!({"threadId":"t","messageId":"c"})).await.1["data"]["resolution"],
        json!({"authorName":"Me","summary":"Answered: A"})
    );
    assert_eq!(msg(json!({"threadId":"t","clientKey":"client-a"})).await.1["data"]["message"]["payload"]["text"].as_str().unwrap().len(),2051);

    // Auth: missing/invalid API key -> 401; unbound deployment key -> 403 no_person (even on invalid body).
    for path in ["/api/reads/read_thread_window", "/api/reads/read_message"] {
        assert_eq!(
            support::raw_path(
                addr,
                "POST",
                path,
                &[("Content-Type", "application/json")],
                "{}"
            )
            .await
            .0,
            401
        );
        let (st, body) = support::raw_path(
            addr,
            "POST",
            path,
            &[
                ("Content-Type", "application/json"),
                ("X-API-Key", "deployment"),
            ],
            "{}",
        )
        .await;
        assert_eq!(st, 403, "{body}");
        assert_eq!(body["problems"][0]["code"], "no_person");
    }

    // Regression: cursor createdAt matches Zod z.iso.datetime() (seconds required, arbitrary fractional digits allowed, no extra too_small on "").
    assert_eq!(
        page(json!({"id":"t","before":{"createdAt":"2026-01-01T00:00Z","id":"c"}}))
            .await
            .0,
        400
    );
    assert_eq!(
        page(json!({"id":"t","before":{"createdAt":"2026-01-01T00:00:00.1234567890Z","id":"c"}}))
            .await
            .0,
        200
    );
    let (st, empty_dt) = page(json!({"id":"t","before":{"createdAt":"","id":"c"}})).await;
    assert_eq!(st, 400, "{empty_dt}");
    assert_eq!(empty_dt["details"]["issues"].as_array().unwrap().len(), 1);
    assert_eq!(empty_dt["details"]["issues"][0]["format"], "datetime");

    // Regression: read_message union surfaces single-branch unrecognized_keys and keeps invalid_union when both selectors are given.
    let (st, extra) = msg(json!({"threadId":"t","messageId":"c","extra":true})).await;
    assert_eq!(st, 400, "{extra}");
    assert_eq!(extra["details"]["issues"][0]["code"], "unrecognized_keys");
    let (st, both) = msg(json!({"threadId":"t","messageId":"c","clientKey":"client-c"})).await;
    assert_eq!(st, 400, "{both}");
    assert_eq!(both["details"]["issues"][0]["code"], "invalid_union");
    for bad in [
        json!({"id":"t","around":"c","before":{"createdAt":"2025-01-01T00:00:00.000Z","id":"c"}}),
        json!({"id":"t","limit":0}),
        json!({"id":"t","limit":1.5}),
    ] {
        assert_eq!(page(bad).await.0, 400);
    }
    for bad in [
        json!({"threadId":"t","clientKey":"short"}),
        json!({"threadId":"t","clientKey":"bad/key!!"}),
    ] {
        assert_eq!(msg(bad).await.0, 400);
    }

    // Limits + anchors: limit=1 on middle anchor returns both cursors; empty edges and empty thread return null cursors.
    let (st, one) = page(json!({"id":"t","around":"c","limit":1})).await;
    assert_eq!(st, 200, "{one}");
    assert_eq!(one["data"]["rows"].as_array().unwrap().len(), 1);
    assert_eq!(one["data"]["older"]["id"], "c");
    assert_eq!(one["data"]["newer"]["id"], "c");
    assert_eq!(one["data"]["headMessageId"], "e");
    let (st, past_oldest) = page(
        json!({"id":"t","before":{"createdAt":"2024-12-31T00:00:01.000Z","id":"bad-anchor-blank"}}),
    )
    .await;
    assert_eq!(st, 200, "{past_oldest}");
    assert_eq!(
        past_oldest["data"],
        json!({"thread":{"id":"t","computedTitle":"Notes"},"rows":[],"older":null,"newer":null,"headMessageId":"e"})
    );
    let (st, bad_anchors) =
        page(json!({"id":"t","before":{"createdAt":"2025-01-01T00:00:00.000Z","id":"a"}})).await;
    assert_eq!(st, 200, "{bad_anchors}");
    assert_eq!(bad_anchors["data"]["rows"].as_array().unwrap().len(), 3);
    for row in bad_anchors["data"]["rows"].as_array().unwrap() {
        assert!(
            row["payload"].get("anchor").is_none(),
            "malformed/non-element anchor leaked: {row}"
        );
    }

    // Regression: malformed-JSON resolved questionnaire must NOT attach resolution; review verdicts + redacted/oversized checks.
    db.read().await.batch_execute(r#"
        INSERT INTO threads(id,participants,created_at,host_kind,host_id,initiator_id,last_active_at,title)
        VALUES ('empty','["me"]','2025','user','me','me','2025',NULL);
        INSERT INTO messages(id,sender_id,thread_id,created_at,type,payload,client_key,resolved_at) VALUES
          ('bad-q','me','t','2024-01-01T00:00:00.000Z','questionnaire','{not-json','client-bad-q','2025'),
          ('bad-a','other','t','2024-01-01T00:00:01.000Z','answer','{"resolvesMessageId":"bad-q","option":"Yes"}','client-bad-a',NULL),
          ('rev','me','t','2024-01-01T00:00:02.000Z','review','{"title":"Ship"}','client-rev','2025'),
          ('verd','other','t','2024-01-01T00:00:03.000Z','verdict','{"resolvesMessageId":"rev","decision":"reject","note":"Needs test"}','client-verd',NULL),
          ('hud-live','me','t','2024-01-01T00:00:04.000Z','huddle','{"startedAt":"2025-01-01T00:00:00.000Z","endedAt":null,"people":["secret"]}','client-hud-live',NULL),
          ('hud-red','me','t','2024-01-01T00:00:05.000Z','huddle','{"startedAt":"2025-01-01T00:00:00.000Z","endedAt":null,"redacted":true}','client-hud-red',NULL),
          ('huge','me','t','2024-01-01T00:00:06.000Z','plain',json_build_object('text',repeat('x', 8 * 1024 * 1024))::text,'client-huge',NULL);
    "#).await.unwrap();
    let (st, bad_q) = msg(json!({"threadId":"t","messageId":"bad-q"})).await;
    assert_eq!(st, 200, "{bad_q}");
    assert_eq!(
        bad_q["data"]["message"]["payload"],
        json!({"text":"Message"})
    );
    assert!(bad_q["data"].get("resolution").is_none(), "{bad_q}");
    assert_eq!(
        msg(json!({"threadId":"t","messageId":"rev"})).await.1["data"]["resolution"],
        json!({"authorName":"Other","summary":"Rejected: Needs test"})
    );
    let (st, empty_t) = page(json!({"id":"empty"})).await;
    assert_eq!(st, 200, "{empty_t}");
    assert_eq!(
        empty_t["data"],
        json!({"thread":{"id":"empty","computedTitle":"Me"},"rows":[],"older":null,"newer":null,"headMessageId":null})
    );
    let (st, hud_page) = page(json!({"id":"t","around":"hud-live","limit":3})).await;
    assert_eq!(st, 200, "{hud_page}");
    assert_eq!(
        hud_page["data"]["rows"][0]["payload"],
        json!({"redacted":true})
    );
    assert_eq!(
        hud_page["data"]["rows"][1]["payload"],
        json!({"text":"Structured message","startedAt":"2025-01-01T00:00:00.000Z","endedAt":null})
    );
    // Size limit: live >8MiB -> 422 message_too_large; outsider -> 422 not_found; redacted >8MiB -> 200 redacted.
    let (st, too_big) = msg(json!({"threadId":"t","messageId":"huge"})).await;
    assert_eq!(st, 422, "{too_big}");
    assert_eq!(too_big["problems"][0]["code"], "message_too_large");
    let (st, outsider_big) = support::raw_path(
        addr,
        "POST",
        "/api/reads/read_message",
        &[
            ("Content-Type", "application/json"),
            ("X-API-Key", "outsider-secret"),
        ],
        &json!({"threadId":"t","messageId":"huge"}).to_string(),
    )
    .await;
    assert_eq!(st, 422, "{outsider_big}");
    assert_eq!(outsider_big["problems"][0]["code"], "not_found");
    db.read()
        .await
        .execute(
            "UPDATE messages SET redacted_at='2025' WHERE id='huge'",
            &[],
        )
        .await
        .unwrap();
    let (st, redacted_big) = msg(json!({"threadId":"t","messageId":"huge"})).await;
    assert_eq!(st, 200, "{redacted_big}");
    assert_eq!(
        redacted_big["data"]["message"]["payload"],
        json!({"redacted":true})
    );
    server.abort();
}
