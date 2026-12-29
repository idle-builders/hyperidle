use crate::support;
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
    let call = async |key: &'static str, input: Value| {
        support::raw_path(
            addr,
            "POST",
            "/api/reads/read_message",
            &[("Content-Type", "application/json"), ("X-API-Key", key)],
            &input.to_string(),
        )
        .await
    };
    let msg = async |input: Value| call("secret", input).await;
    db.read().await.execute(r#"UPDATE messages SET payload=(payload::jsonb || '{"change":{"from":"Old","to":"New"}}'::jsonb)::text WHERE id IN ('a','b','e')"#, &[]).await.unwrap();
    let (_, proposal) = msg(json!({"threadId":"t","messageId":"a"})).await;
    assert_eq!(
        proposal["data"]["message"]["payload"]["change"],
        json!({"from":"Old","to":"New"})
    );
    let (_, full) = msg(json!({"threadId":"t","messageId":"e"})).await;
    assert_eq!(full["data"]["message"]["payload"]["text"], "private body");
    assert_eq!(full["data"]["message"]["payload"]["format"], "html");
    assert_eq!(msg(json!({"threadId":"t","messageId":"f"})).await.0, 422);
    assert_eq!(
        msg(json!({"threadId":"t","clientKey":"client-b"})).await.1["data"],
        json!({"message":null})
    );
    let resolution =
        async || msg(json!({"threadId":"t","messageId":"c"})).await.1["data"]["resolution"].clone();
    assert_eq!(
        resolution().await,
        json!({"authorName":"Me","summary":"Answered: A"})
    );
    // The latest answer is the one that stands.
    db.read().await.batch_execute(r#"INSERT INTO messages(id,sender_id,thread_id,created_at,type,payload,client_key) VALUES
          ('later','other','t','2025-01-02T00:00:00.000Z','answer','{"resolvesMessageId":"c","option":"B"}','client-later');"#).await.unwrap();
    assert_eq!(
        resolution().await,
        json!({"authorName":"Other","summary":"Answered: B"})
    );
    assert_eq!(msg(json!({"threadId":"t","clientKey":"client-a"})).await.1["data"]["message"]["payload"]["text"].as_str().unwrap().len(),2051);

    // Auth: missing/invalid API key -> 401; unbound deployment key -> 403 no_person (even on invalid body).
    assert_eq!(
        support::raw_path(
            addr,
            "POST",
            "/api/reads/read_message",
            &[("Content-Type", "application/json")],
            "{}"
        )
        .await
        .0,
        401
    );
    let (st, body) = call("deployment", json!({})).await;
    assert_eq!(st, 403, "{body}");
    assert_eq!(body["problems"][0]["code"], "no_person");

    // Regression: read_message union surfaces single-branch unrecognized_keys and keeps invalid_union when both selectors are given.
    let (st, extra) = msg(json!({"threadId":"t","messageId":"c","extra":true})).await;
    assert_eq!(st, 400, "{extra}");
    assert_eq!(extra["details"]["issues"][0]["code"], "unrecognized_keys");
    let (st, both) = msg(json!({"threadId":"t","messageId":"c","clientKey":"client-c"})).await;
    assert_eq!(st, 400, "{both}");
    assert_eq!(both["details"]["issues"][0]["code"], "invalid_union");
    for bad in [
        json!({"threadId":"t","clientKey":"short"}),
        json!({"threadId":"t","clientKey":"bad/key!!"}),
    ] {
        assert_eq!(msg(bad).await.0, 400);
    }

    // Regression: malformed-JSON resolved questionnaire must NOT attach resolution; review verdicts + redacted/oversized checks.
    db.read().await.batch_execute(r#"
        INSERT INTO messages(id,sender_id,thread_id,created_at,type,payload,client_key,resolved_at) VALUES
          ('bad-q','me','t','2024-01-01T00:00:00.000Z','questionnaire','{not-json','client-bad-q','2025'),
          ('bad-a','other','t','2024-01-01T00:00:01.000Z','answer','{"resolvesMessageId":"bad-q","option":"Yes"}','client-bad-a',NULL),
          ('rev','me','t','2024-01-01T00:00:02.000Z','review','{"title":"Ship"}','client-rev','2025'),
          ('verd','other','t','2024-01-01T00:00:03.000Z','verdict','{"resolvesMessageId":"rev","decision":"reject","note":"Needs test"}','client-verd',NULL),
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
