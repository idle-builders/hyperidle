use crate::support;
use serde_json::{Value, json};
use tokio::net::TcpListener;
#[test]
#[ignore = "requires disposable PostgreSQL"]
fn request_pages() {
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
    db.read().await.batch_execute(r#"
UPDATE users SET key_hash=encode(sha256('agent'),'hex') WHERE id='sys';
INSERT INTO threads(id,participants,created_at,host_kind,host_id,initiator_id,last_active_at)
VALUES('t','[]','2025','team','t','me','2025'),('hidden','[]','2025','document','private','other','2025');
INSERT INTO documents(id,title,body,format,status,updated_by,created_at,updated_at,scope_kind,scope_id)
VALUES('private','Secret','Private','markdown','active','other','2025','2025','user','other');
INSERT INTO messages(id,sender_id,thread_id,created_at,type,payload,client_key)
SELECT i::text,'other','hidden','2025-02-01T00:00:00Z','questionnaire','{"title":"Private","question":"?","options":[]}',i::text FROM generate_series(1,60) i;
INSERT INTO messages(id,sender_id,thread_id,created_at,type,payload,client_key) VALUES
('a','other','t','2025-01-01T00:00:00Z','questionnaire','{"title":"Which","question":"?","options":[]}', 'a'),
('b','other','t','2025-01-01T01:00:00+01:00','review','{"title":"Approve","reviewer":"me","reasoning":[],"taskId":"task","previousReviewId":"old"}','b'),
('old','other','t','2024-01-01T00:00:00Z','review','{"title":"Old","reasoning":[]}', 'old'),
('wrong','other','t','2025-02-01T00:00:00Z','review','{"title":"Wrong","reviewer":"outsider","reasoning":[]}', 'wrong'),
('self','me','t','2025-02-02T00:00:00Z','review','{"title":"Self","reasoning":[]}', 'self');
"#).await.unwrap();
    let call = async |key: &str, v: Value| {
        support::raw_path(
            addr,
            "POST",
            "/api/reads/list_requests",
            &[("Content-Type", "application/json"), ("X-API-Key", key)],
            &v.to_string(),
        )
        .await
    };
    let (st, first) = call("secret", json!({"limit":1})).await;
    assert_eq!(st, 200, "{first}");
    assert_eq!(first["data"]["items"][0]["messageId"], "b");
    assert_eq!(first["data"]["items"][0]["taskId"], "task");
    assert!(first["data"]["items"][0].get("reviewer").is_none());
    let (_, last) = call("secret", json!({"before":first["data"]["next"]})).await;
    assert_eq!(last["data"]["items"].as_array().unwrap().len(), 1);
    assert_eq!(last["data"]["items"][0]["messageId"], "a");
    assert_eq!(last["data"]["next"], Value::Null);
    assert_eq!(call("agent", json!({})).await.1["data"], last["data"]);
    assert_eq!(call("deployment", json!({"limit":0})).await.0, 403);
    assert_eq!(call("secret", json!({"limit":51})).await.0, 400);
    assert_eq!(
        support::action(addr, "list_requests", Some("secret"), json!({}))
            .await
            .0,
        404
    );

    // Unauthenticated request is rejected with 401.
    assert_eq!(
        support::raw_path(
            addr,
            "POST",
            "/api/reads/list_requests",
            &[("Content-Type", "application/json")],
            "{}",
        )
        .await
        .0,
        401
    );

    // Validation parity with Zod z.iso.datetime({ offset: true }) and strict schemas.
    for bad in [
        json!({"limit": 0}),
        json!({"limit": 1.5}),
        json!({"extra": true}),
        json!({"before": {"createdAt": "2026-01-01T00:00:00Z"}}),
        json!({"before": {"createdAt": "2026-01-01T00:00:00Z", "messageId": ""}}),
        json!({"before": {"createdAt": "2026-01-01T00:00:00Z", "messageId": "a", "extra": 1}}),
        json!({"before": {"createdAt": "2026-01-01T00:00Z", "messageId": "a"}}),
        json!({"before": {"createdAt": "2026-01-01T00:00+01:00", "messageId": "a"}}),
        json!({"before": {"createdAt": "2026-01-01T00:00:00z", "messageId": "a"}}),
        json!({"before": {"createdAt": "2026-01-01t00:00:00Z", "messageId": "a"}}),
        json!({"before": {"createdAt": "2026-01-01 00:00:00Z", "messageId": "a"}}),
        json!({"before": {"createdAt": "2026-01-01T00:00:60Z", "messageId": "a"}}),
        json!({"before": {"createdAt": "2026-01-01T00:00:00", "messageId": "a"}}),
        json!({"before": {"createdAt": "2026-01-01T00:00:00+0100", "messageId": "a"}}),
    ] {
        let (code, body) = call("secret", bad.clone()).await;
        assert_eq!(code, 400, "expected 400 for {bad}, got {code}: {body}");
    }

    // Valid ISO-8601 cursors beyond Postgres's +-15:59 text cast limit and year 0000
    // must not fail with 500.
    let (code, wide_tz) = call(
        "secret",
        json!({"before": {"createdAt": "2025-01-01T20:00:00+20:00", "messageId": "b"}}),
    )
    .await;
    assert_eq!(code, 200, "{wide_tz}");
    assert_eq!(wide_tz["data"]["items"].as_array().unwrap().len(), 1);
    assert_eq!(wide_tz["data"]["items"][0]["messageId"], "a");

    let (code, year_zero) = call(
        "secret",
        json!({"before": {"createdAt": "0000-01-01T00:00:00Z", "messageId": "z"}}),
    )
    .await;
    assert_eq!(code, 200, "{year_zero}");
    assert_eq!(year_zero["data"], json!({"items": [], "next": null}));

    // Unrelated rows with non-timestamp created_at, malformed team/factory participants,
    // visibility edge cases, and verdict-based supersession across time zones.
    db.read().await.batch_execute(r#"
INSERT INTO users(id,name,kind,role,status,created_at,owner_user_id,key_hash) VALUES
  ('owned-bot','OwnedBot','ai','agent','active','2025','me',NULL);
UPDATE users SET key_hash=encode(sha256('sys-prop'),'hex') WHERE id='system:propagation';
INSERT INTO documents(id,title,body,format,status,updated_by,created_at,updated_at,scope_kind,scope_id) VALUES
  ('owned-private','Owned','Private','markdown','active','owned-bot','2025','2025','user','owned-bot'),
  ('factory-doc','Factory','Public','markdown','active','other','2025','2025','factory',NULL);
INSERT INTO threads(id,participants,created_at,host_kind,host_id,initiator_id,last_active_at) VALUES
  ('team-bad-parts','corrupt','2025','team','t','other','2025'),
  ('factory-bad-parts','[123]','2025','factory','f','other','2025'),
  ('dm-ok','["me","other"]','2025','user','other','other','2025'),
  ('dm-empty-member','["me",""]','2025','user','other','other','2025'),
  ('doc-owned','[]','2025','document','owned-private','other','2025'),
  ('doc-factory','[]','2025','document','factory-doc','other','2025');
INSERT INTO messages(id,sender_id,thread_id,created_at,type,payload,client_key,resolved_at) VALUES
  ('plain-bad-ts','other','t','2025','plain','{"text":"legacy"}','plain-bad-ts',NULL),
  ('rev-bad-ts','other','t','2025','review','{"title":"Bad","reasoning":[],"taskId":"k-live"}','rev-bad-ts','2025'),
  ('team-q','other','team-bad-parts','2025-03-01T00:00:00Z','questionnaire','{"title":"TeamQ","question":"?","options":[],"taskId":"ignore-me"}','team-q',NULL),
  ('factory-q','other','factory-bad-parts','2025-03-01T00:00:00.000001Z','questionnaire','{"title":"FactoryQ","question":"?","options":[]}','factory-q',NULL),
  ('dm-bad-q','other','dm-empty-member','2025-03-01T00:00:02Z','questionnaire','{"title":"BadDM","question":"?","options":[]}','dm-bad-q',NULL),
  ('doc-owned-q','other','doc-owned','2025-03-01T00:00:03Z','questionnaire','{"title":"OwnedDoc","question":"?","options":[]}','doc-owned-q',NULL),
  ('doc-factory-q','other','doc-factory','2025-03-01T00:00:04Z','questionnaire','{"title":"FactoryDoc","question":"?","options":[]}','doc-factory-q',NULL),
  ('rev-null-reviewer','other','dm-ok','2025-03-01T00:00:05Z','review','{"title":"NullRev","reviewer":null,"reasoning":[]}','rev-null-reviewer',NULL),
  ('rev-redacted-flag','other','dm-ok','2025-03-01T00:00:06Z','review','{"title":"Redacted","redacted":true,"reasoning":[]}','rev-redacted-flag',NULL),
  ('rev-sup-old','other','dm-ok','2025-03-01T01:00:00+01:00','review','{"title":"Old","reasoning":[],"taskId":"k-tz"}','rev-sup-old',NULL),
  ('rev-sup-new','other','dm-ok','2025-03-01T00:00:00.000001Z','review','{"title":"New","reasoning":[],"taskId":"k-tz"}','rev-sup-new','2025-03-01T00:00:09Z'),
  ('rev-tie-open','other','dm-ok','2025-03-01T00:00:00.000Z','review','{"title":"Tie","reasoning":[],"taskId":"k-tie"}','rev-tie-open',NULL),
  ('rev-tie-done','other','dm-ok','2025-03-01T01:00:00+01:00','review','{"title":"TieDone","reasoning":[],"taskId":"k-tie"}','rev-tie-done','2025-03-01T00:00:09Z'),
  ('rev-live','other','t','2025-03-01T00:00:00Z','review','{"title":"Live","reasoning":[],"taskId":"k-live"}','rev-live',NULL);
"#).await.unwrap();

    let (code, page) = call(
        "secret",
        json!({"limit": 20, "before": {"createdAt": "2026-01-01T00:00:00.1234567890-00:00", "messageId": "z"}}),
    )
    .await;
    assert_eq!(code, 200, "{page}");
    let ids: Vec<&str> = page["data"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["messageId"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        vec![
            "doc-factory-q",
            "doc-owned-q",
            "factory-q",
            "team-q",
            "rev-tie-open",
            "rev-live",
            "b",
            "a",
        ]
    );
    // Questionnaire taskId is forced to null even when present in payload.
    let team_q = page["data"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["messageId"] == "team-q")
        .unwrap();
    assert_eq!(team_q["taskId"], Value::Null);

    // system:propagation cannot see document-hosted threads even for factory documents,
    // and cannot review, while team/factory threads remain readable.
    let (code, sys_page) = call("sys-prop", json!({"limit": 20})).await;
    assert_eq!(code, 200, "{sys_page}");
    let sys_ids: Vec<&str> = sys_page["data"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["messageId"].as_str().unwrap())
        .collect();
    assert_eq!(sys_ids, vec!["factory-q", "team-q", "a"]);

    server.abort();
}
