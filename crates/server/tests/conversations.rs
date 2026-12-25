mod support;
use serde_json::{Value, json};
use tokio::net::TcpListener;
#[test]
#[ignore = "requires disposable PostgreSQL"]
fn conversations() {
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
 UPDATE messages SET payload=json_build_object('text','Hi'||'😀','huddle','h')::text WHERE id='a';
 UPDATE messages SET payload='{"text":"hidden","redacted":true}' WHERE id='b';
 UPDATE messages SET type='questionnaire',payload='{"question":"Which?"}',resolved_at='2025' WHERE id='c';
 UPDATE messages SET type='answer',payload='{"resolvesMessageId":"c","option":"A"}' WHERE id='d';
 UPDATE messages SET payload='{"format":"html","text":"private body"}' WHERE id='e';
 UPDATE messages SET deleted_at='2025' WHERE id='f';"#).await.unwrap();
    let list =
        async |input: Value| support::action(addr, "search_threads", Some("secret"), input).await;
    let open = async |id: &str| {
        support::action(addr, "open_thread", Some("secret"), json!({"id":id})).await
    };
    let (st, v) = list(json!({})).await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["data"].as_array().unwrap().len(), 1);
    let thread = &v["data"][0];
    assert_eq!(thread["computedTitle"], "Notes");
    assert_eq!(thread["lastMessagePreview"], "An app");
    assert_eq!(
        list(json!({"member":"other"})).await.1["data"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        list(json!({"text":"Hi"})).await.1["data"][0]["matchedMessageId"],
        "a"
    );
    assert_eq!(
        list(json!({"text":"private body"})).await.1["data"],
        json!([])
    );
    assert_eq!(
        list(json!({"text":"Notes"})).await.1["data"][0]["matchedMessageId"],
        Value::Null
    );
    assert_eq!(list(json!({"mine":false})).await.1["data"], json!([]));
    assert_eq!(
        list(json!({"ids":[],"text":"Notes"})).await.1["data"],
        json!([])
    );
    assert_eq!(list(json!({"limit":51})).await.0, 400);
    assert_eq!(open("hidden").await.0, 422);
    let (st, v) = open("t").await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["data"]["members"][1]["name"], "Other");
    assert_eq!(v["data"]["messages"][0]["id"], "f");
    assert_eq!(v["data"]["thread"]["members"], json!(["me", "other"]));
    db.read().await.batch_execute(r#"UPDATE messages SET payload='{"text":"Hi"}' WHERE id='a';
    INSERT INTO messages(id,sender_id,thread_id,created_at,type,payload,client_key) VALUES
    ('ask','other','t','2026','questionnaire','{"question":"Help?"}','ask'),
    ('reply','other','t','2027','plain','{"text":"Hello","refs":[{"kind":"mention","identityId":"me"}]}','reply')"#).await.unwrap();
    assert_eq!(open("t").await.1["data"]["headMessageId"], "ask");
    let v = list(json!({})).await.1;
    assert_eq!(v["data"][0]["need"], "input");
    assert_eq!(v["data"][0]["mentionsYou"], true);
    server.abort();
}

async fn setup_server(
    url: &str,
    schema: &str,
    seed_sql: &str,
) -> (
    std::sync::Arc<tokio::sync::RwLock<tokio_postgres::Client>>,
    std::net::SocketAddr,
    tokio::task::JoinHandle<()>,
) {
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
         INSERT INTO users(id,name,kind,role,status,created_at,key_hash,owner_user_id,discipline) VALUES
           ('me','Me','human','member','active','2025',encode(sha256('secret'),'hex'),NULL,'eng'),
           ('other','Other','human','member','active','2025',encode(sha256('other-secret'),'hex'),NULL,'design'),
           ('outsider','Outsider','human','member','active','2025',encode(sha256('outsider-secret'),'hex'),NULL,NULL),
           ('my-agent','My Agent','ai','member','active','2025',encode(sha256('agent-secret'),'hex'),'me','ops'),
           ('other-agent','Other Agent','ai','member','active','2025',NULL,'other',NULL),
           ('system:propagation','HyperIdle','ai','system','active','2025',encode(sha256('system-secret'),'hex'),NULL,NULL);
         INSERT INTO teams(id,name,created_at,is_global) VALUES
           ('t','Team','2025',false),
           ('t_out','OutTeam','2025',false);
         INSERT INTO user_teams(user_id,team_id) VALUES
           ('me','t'),
           ('other','t'),
           ('my-agent','t'),
           ('other-agent','t'),
           ('outsider','t_out');",
    )
    .await
    .unwrap();
    if !seed_sql.is_empty() {
        db.batch_execute(seed_sql).await.unwrap();
    }
    let db = std::sync::Arc::new(tokio::sync::RwLock::new(db));
    let app = hyperidle_server::router(hyperidle_server::Inbox::new(db.clone()), "deployment", "1")
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (db, addr, server)
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn redaction_hides_payload_and_column_redacted_text() {
    support::migrated(async |url, schema| {
        let (_db, addr, server) = setup_server(
            url,
            schema,
            r#"
            INSERT INTO threads(id,participants,created_at,host_kind,host_id,initiator_id,last_active_at,title) VALUES
              ('t-payload','["me","other"]','2025','user','me','me','2025-01-05','Payload Redacted'),
              ('t-html','["me","other"]','2025','user','me','me','2025-01-04','HTML Redacted'),
              ('t-col','["me","other"]','2025','user','me','me','2025-01-03','Column Redacted'),
              ('t-nul','["me","other"]','2025','user','me','me','2025-01-02','Nul Redacted');
            INSERT INTO messages(id,sender_id,thread_id,created_at,type,payload,client_key,redacted_at) VALUES
              ('m-payload','other','t-payload','2025-01-05','plain',
                '{"text":"secret-payload-text","redacted":true,"refs":[{"kind":"mention","identityId":"me"}]}','m-payload',NULL),
              ('m-html','other','t-html','2025-01-04','plain',
                '{"format":"html","text":"<title>Secret App Title</title>","redacted":true}','m-html',NULL),
              ('m-col','other','t-col','2025-01-03','plain',
                '{"text":"secret-column-text","refs":[{"kind":"mention","identityId":"me"}]}','m-col','2025-01-03'),
              ('m-nul-ask','other','t-nul','2025-01-02','review',
                '{"title":"secret-nul\u0000","reasoning":["hidden"],"redacted":true}','m-nul-ask',NULL);
            "#,
        )
        .await;

        let (st, listed) = support::action(addr, "search_threads", Some("secret"), json!({})).await;
        assert_eq!(st, 200, "{listed}");
        let by_id: std::collections::HashMap<_, _> = listed["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| (r["id"].as_str().unwrap(), r))
            .collect();

        for id in ["t-payload", "t-html", "t-col", "t-nul"] {
            let row = by_id[id];
            assert_eq!(row["lastSenderId"], "other", "{id}: {row}");
            assert_eq!(row["lastMessagePreview"], Value::Null, "{id}: {row}");
            assert_eq!(row["mentionsYou"], false, "{id}: {row}");
            assert_eq!(row["need"], Value::Null, "{id}: {row}");
            // A version is made from the text, so a hidden message has none.
            let opened =
                support::action(addr, "open_thread", Some("secret"), json!({"id":id})).await;
            let message = &opened.1["data"]["messages"][0];
            assert_eq!(message["version"], Value::Null, "{id}: {message}");
            let read = support::raw_path(
                addr,
                "POST",
                "/api/reads/read_message",
                &[
                    ("Content-Type", "application/json"),
                    ("X-API-Key", "secret"),
                ],
                &json!({"threadId":id,"messageId":message["id"]}).to_string(),
            )
            .await;
            assert_eq!(read.0, 200, "{id}: {read:?}");
            assert_eq!(read.1["data"]["message"]["version"], Value::Null, "{id}");
        }

        let raw_list = listed.to_string();
        for forbidden in [
            "secret-payload-text",
            "Secret App Title",
            "secret-column-text",
            "secret-nul",
        ] {
            assert!(
                !raw_list.contains(forbidden),
                "leaked {forbidden} in {raw_list}"
            );
        }

        for id in ["t-payload", "t-html", "t-col", "t-nul"] {
            let (st, opened) =
                support::action(addr, "open_thread", Some("secret"), json!({"id": id})).await;
            assert_eq!(st, 200, "{id}: {opened}");
            assert_eq!(
                opened["data"]["messages"][0]["payload"],
                json!({"redacted": true}),
                "{id}"
            );
            assert_eq!(opened["data"]["headMessageId"], Value::Null, "{id}");
            let raw = opened.to_string();
            for forbidden in [
                "secret-payload-text",
                "Secret App Title",
                "secret-column-text",
                "secret-nul",
            ] {
                assert!(
                    !raw.contains(forbidden),
                    "leaked {forbidden} in open_thread({id}): {raw}"
                );
            }
        }

        for query in [
            "secret-payload-text",
            "Secret App Title",
            "secret-column-text",
        ] {
            let (st, res) = support::action(
                addr,
                "search_threads",
                Some("secret"),
                json!({"text": query}),
            )
            .await;
            assert_eq!(st, 200);
            assert_eq!(
                res["data"],
                json!([]),
                "text search matched redacted {query}"
            );
        }

        server.abort();
    });
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn reviewer_and_superseded_rules() {
    support::migrated(async |url, schema| {
        let (_db, addr, server) = setup_server(
            url,
            schema,
            r#"
            INSERT INTO threads(id,participants,created_at,host_kind,host_id,initiator_id,last_active_at,title) VALUES
              ('t-for-other','["me","other","my-agent"]','2025','team','t','my-agent','2025-01-10','For Other'),
              ('t-for-me','["me","other","my-agent"]','2025','team','t','my-agent','2025-01-09','For Me'),
              ('t-blank-rev','["me","other","my-agent"]','2025','team','t','my-agent','2025-01-08','Blank Reviewer'),
              ('t-self-rev','["me","other"]','2025','team','t','me','2025-01-07','Self Review'),
              ('t-nul-rev','["me","other","my-agent"]','2025','team','t','my-agent','2025-01-06','Nul Reviewer'),
              ('t-priority','["me","other","my-agent"]','2025','team','t','my-agent','2025-01-05','Priority'),
              ('t-prev-same','["me","my-agent"]','2025','team','t','my-agent','2025-01-04','Prev Same'),
              ('t-prev-cross-a','["me","my-agent"]','2025','team','t','my-agent','2025-01-03','Cross A'),
              ('t-prev-cross-b','["me","my-agent"]','2025','team','t','my-agent','2025-01-02','Cross B'),
              ('t-sup-null','["me","my-agent"]','2025','team','t','my-agent','2025-01-01','Sup Null Task'),
              ('t-sup-same-task','["me","my-agent"]','2025','team','t','my-agent','2024-12-31','Sup Same Task'),
              ('t-sup-diff-task','["me","my-agent"]','2025','team','t','my-agent','2024-12-30','Sup Diff Task'),
              ('t-sup-diff-sender','["me","my-agent","other-agent"]','2025','team','t','my-agent','2024-12-29','Sup Diff Sender'),
              ('t-sup-open-later','["me","my-agent"]','2025','team','t','my-agent','2024-12-28','Sup Open Later'),
              ('t-sup-same-time','["me","my-agent"]','2025','team','t','my-agent','2024-12-27','Sup Same Time');

            INSERT INTO messages(id,sender_id,thread_id,created_at,type,payload,client_key,resolved_at) VALUES
              ('r-other','my-agent','t-for-other','2025-01-10T01:00:00Z','review','{"title":"Check","reasoning":["x"],"reviewer":"other"}','r-other',NULL),
              ('r-me','my-agent','t-for-me','2025-01-09T01:00:00Z','review','{"title":"Check","reasoning":["x"],"reviewer":"me"}','r-me',NULL),
              ('r-blank','my-agent','t-blank-rev','2025-01-08T01:00:00Z','review','{"title":"Check","reasoning":["x"],"reviewer":""}','r-blank',NULL),
              ('r-self','me','t-self-rev','2025-01-07T01:00:00Z','review','{"title":"Mine","reasoning":["x"],"reviewer":"me"}','r-self',NULL),
              ('r-nul','my-agent','t-nul-rev','2025-01-06T01:00:00Z','review','{"title":"Check\u0000","reasoning":["x"],"reviewer":"other"}','r-nul',NULL),

              ('p-rev','my-agent','t-priority','2025-01-05T01:00:00Z','review','{"title":"Rev","reasoning":["x"]}','p-rev',NULL),
              ('p-hq','other','t-priority','2025-01-05T02:00:00Z','questionnaire','{"title":"Q","question":"H?","options":["A"]}','p-hq',NULL),
              ('p-aq','my-agent','t-priority','2025-01-05T03:00:00Z','questionnaire','{"title":"Q","question":"A?","options":["A"]}','p-aq',NULL),

              ('ps-old','my-agent','t-prev-same','2025-01-04T01:00:00Z','review','{"title":"Old","reasoning":["x"]}','ps-old',NULL),
              ('ps-new','my-agent','t-prev-same','2025-01-04T02:00:00Z','review','{"title":"New","reasoning":["y"],"previousReviewId":"ps-old"}','ps-new','2025-01-04T03:00:00Z'),

              ('pc-a','my-agent','t-prev-cross-a','2025-01-03T01:00:00Z','review','{"title":"In A","reasoning":["x"]}','pc-a',NULL),
              ('pc-b','my-agent','t-prev-cross-b','2025-01-02T02:00:00Z','review','{"title":"In B","reasoning":["y"],"previousReviewId":"pc-a"}','pc-b','2025-01-02T03:00:00Z'),

              ('sn-1','my-agent','t-sup-null','2025-01-01T01:00:00Z','review','{"title":"Old","reasoning":["x"]}','sn-1',NULL),
              ('sn-2','my-agent','t-sup-null','2025-01-01T02:00:00Z','review','{"title":"New","reasoning":["y"]}','sn-2','2025-01-01T03:00:00Z'),

              ('st-1','my-agent','t-sup-same-task','2024-12-31T01:00:00Z','review','{"title":"Old","reasoning":["x"],"taskId":"k1"}','st-1',NULL),
              ('st-2','my-agent','t-sup-same-task','2024-12-31T02:00:00Z','review','{"title":"New","reasoning":["y"],"taskId":"k1"}','st-2','2024-12-31T03:00:00Z'),

              ('dt-1','my-agent','t-sup-diff-task','2024-12-30T01:00:00Z','review','{"title":"A","reasoning":["x"],"taskId":"k1"}','dt-1',NULL),
              ('dt-2','my-agent','t-sup-diff-task','2024-12-30T02:00:00Z','review','{"title":"B","reasoning":["y"],"taskId":"k2"}','dt-2','2024-12-30T03:00:00Z'),

              ('ds-1','my-agent','t-sup-diff-sender','2024-12-29T01:00:00Z','review','{"title":"A","reasoning":["x"]}','ds-1',NULL),
              ('ds-2','other-agent','t-sup-diff-sender','2024-12-29T02:00:00Z','review','{"title":"B","reasoning":["y"]}','ds-2','2024-12-29T03:00:00Z'),

              ('ol-1','my-agent','t-sup-open-later','2024-12-28T01:00:00Z','review','{"title":"A","reasoning":["x"]}','ol-1',NULL),
              ('ol-2','my-agent','t-sup-open-later','2024-12-28T02:00:00Z','review','{"title":"B","reasoning":["y"]}','ol-2',NULL),

              ('eq-1','my-agent','t-sup-same-time','2024-12-27T01:00:00Z','review','{"title":"A","reasoning":["x"]}','eq-1',NULL),
              ('eq-2','my-agent','t-sup-same-time','2024-12-27T01:00:00Z','review','{"title":"B","reasoning":["y"]}','eq-2','2024-12-27T02:00:00Z');
            "#,
        )
        .await;

        let ids = json!([
            "t-for-other",
            "t-for-me",
            "t-blank-rev",
            "t-self-rev",
            "t-nul-rev",
            "t-priority",
            "t-prev-same",
            "t-prev-cross-a",
            "t-prev-cross-b",
            "t-sup-null",
            "t-sup-same-task",
            "t-sup-diff-task",
            "t-sup-diff-sender",
            "t-sup-open-later",
            "t-sup-same-time"
        ]);
        let (st, res) =
            support::action(addr, "search_threads", Some("secret"), json!({"ids": ids})).await;
        assert_eq!(st, 200, "{res}");
        let need_for_me: std::collections::HashMap<_, _> = res["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| (r["id"].as_str().unwrap(), r["need"].clone()))
            .collect();

        assert_eq!(need_for_me["t-for-other"], Value::Null);
        assert_eq!(need_for_me["t-for-me"], "review");
        assert_eq!(need_for_me["t-blank-rev"], "review");
        assert_eq!(need_for_me["t-self-rev"], Value::Null);
        assert_eq!(need_for_me["t-nul-rev"], Value::Null);
        assert_eq!(need_for_me["t-priority"], "stuck");
        assert_eq!(need_for_me["t-prev-same"], Value::Null);
        assert_eq!(need_for_me["t-prev-cross-a"], "review");
        assert_eq!(need_for_me["t-prev-cross-b"], Value::Null);
        assert_eq!(need_for_me["t-sup-null"], Value::Null);
        assert_eq!(need_for_me["t-sup-same-task"], Value::Null);
        assert_eq!(need_for_me["t-sup-diff-task"], "review");
        assert_eq!(need_for_me["t-sup-diff-sender"], "review");
        assert_eq!(need_for_me["t-sup-open-later"], "review");
        assert_eq!(need_for_me["t-sup-same-time"], "review");

        // Viewer-relative need via `member: "other"`.
        let (st, for_other) = support::action(
            addr,
            "search_threads",
            Some("secret"),
            json!({"member": "other"}),
        )
        .await;
        assert_eq!(st, 200, "{for_other}");
        let need_for_other: std::collections::HashMap<_, _> = for_other["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| (r["id"].as_str().unwrap(), r["need"].clone()))
            .collect();
        assert_eq!(need_for_other["t-for-other"], "review");
        assert_eq!(need_for_other["t-for-me"], Value::Null);
        assert_eq!(need_for_other["t-nul-rev"], "review");

        // Verify open_thread headMessageId agrees on superseded vs active asks.
        for (id, expected_head) in [
            ("t-prev-same", Value::Null),
            ("t-prev-cross-a", json!("pc-a")),
            ("t-sup-null", Value::Null),
            ("t-sup-same-task", Value::Null),
            ("t-sup-diff-task", json!("dt-1")),
            ("t-sup-open-later", json!("ol-2")),
            ("t-priority", json!("p-aq")),
        ] {
            let (st, opened) =
                support::action(addr, "open_thread", Some("secret"), json!({"id": id})).await;
            assert_eq!(st, 200, "{id}: {opened}");
            assert_eq!(opened["data"]["headMessageId"], expected_head, "{id}");
        }

        server.abort();
    });
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn permissions_before_limits_private_hosts_and_memberships() {
    support::migrated(async |url, schema| {
        let mut seed = String::from(
            r#"
            INSERT INTO documents(id,scope_kind,scope_id,title,body,format,status,version,slot,updated_by,created_at,updated_at) VALUES
              ('doc-revoked','user','other','Revoked Doc','','markdown','active',1,'ordinary','other','2025','2025'),
              ('doc-owned-agent','user','my-agent','Agent Memory','','markdown','active',1,'ordinary','me','2025','2025'),
              ('doc-public','factory',NULL,'Factory Spec','','markdown','active',1,'ordinary','me','2025','2025');

            INSERT INTO threads(id,participants,created_at,host_kind,host_id,initiator_id,last_active_at,title,deleted_at) VALUES
              ('readable-a','["me","other","ghost"]','2025','document','doc-owned-agent','me','2025-01-01','Beacon Readable A',NULL),
              ('readable-b','["me","my-agent"]','2025','document','doc-public','me','2025-01-02','Beacon Readable B',NULL),
              ('doc-missing','["me"]','2025','document','no-such-doc','me','2025-01-09','Beacon Missing Doc',NULL),
              ('deleted-t','["me"]','2025','user','me','me','2025-01-09','Beacon Deleted','2025-01-09'),
              ('other-dm','["other","other-agent"]','2025','agent','other-agent','other','2025-01-08','Beacon Other DM',NULL),
              ('team-unjoined','[]','2025','team','t','other','2025-01-01','Beacon Team Channel',NULL),
              ('team-other-only','["other"]','2025','team','t','other','2025-01-01','Other Team Thread',NULL),
              ('bad-empty-part','["me",""]','2025','user','me','me','2025-01-09','Beacon Bad Empty',NULL),
              ('bad-num-part','["me",42]','2025','user','me','me','2025-01-09','Beacon Bad Num',NULL),
              ('bad-obj-part','{"actor":"me"}','2025','user','me','me','2025-01-09','Beacon Bad Obj',NULL),
              ('bad-json-part','["me"','2025','user','me','me','2025-01-09','Beacon Bad Json',NULL);

            INSERT INTO messages(id,sender_id,thread_id,created_at,type,payload,client_key) VALUES
              ('m-ra','me','readable-a','2025-01-01','plain','{"text":"needle-hit"}','m-ra'),
              ('m-rb','me','readable-b','2025-01-02','plain','{"text":"needle-hit"}','m-rb'),
              ('m-unjoined','other','team-unjoined','2025-01-01','plain','{"text":"unjoined-secret-msg"}','m-unjoined'),
              ('m-team-other','my-agent','team-other-only','2025-01-01','review','{"title":"Needs Other","reasoning":["x"],"reviewer":"other"}','m-team-other'),
              ('m-other-dm','other-agent','other-dm','2025-01-08','review','{"title":"Private","reasoning":["x"],"reviewer":"other"}','m-other-dm'),
              ('m-bad-empty','me','bad-empty-part','2025-01-09','plain','{"text":"needle-hit"}','m-bad-empty'),
              ('m-bad-num','me','bad-num-part','2025-01-09','plain','{"text":"needle-hit"}','m-bad-num');
            "#,
        );
        // 55 revoked private-document threads with stale membership for `me` and newer last_active_at.
        for i in 0..55 {
            seed.push_str(&format!(
                "INSERT INTO threads(id,participants,created_at,host_kind,host_id,initiator_id,last_active_at,title) \
                 VALUES ('revoked-{i:02}','[\"me\",\"other\"]','2025','document','doc-revoked','other','2025-02-01','Beacon Revoked {i:02}');\
                 INSERT INTO messages(id,sender_id,thread_id,created_at,type,payload,client_key) \
                 VALUES ('m-rev-{i:02}','me','revoked-{i:02}','2025-02-01','plain','{{\"text\":\"needle-hit\"}}','m-rev-{i:02}');"
            ));
        }
        let (_db, addr, server) = setup_server(url, schema, &seed).await;

        // Permissions before limits across mine, member, and text search (>50 revoked rows ahead).
        for input in [
            json!({"mine": true, "limit": 2}),
            json!({"member": "me", "limit": 2}),
            json!({"text": "needle-hit", "limit": 2}),
        ] {
            let (st, res) =
                support::action(addr, "search_threads", Some("secret"), input.clone()).await;
            assert_eq!(st, 200, "{input}: {res}");
            let ids: Vec<_> = res["data"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| r["id"].as_str().unwrap())
                .collect();
            assert_eq!(ids, vec!["readable-b", "readable-a"], "{input}");
        }

        // Owned-agent private document is readable by `me` with hostTitle, hidden from `outsider`.
        let (st, opened) = support::action(
            addr,
            "open_thread",
            Some("secret"),
            json!({"id": "readable-a"}),
        )
        .await;
        assert_eq!(st, 200, "{opened}");
        assert_eq!(opened["data"]["hostTitle"], "Agent Memory");
        // Members preserve participant order, drop nonexistent `ghost`, include discipline & isAgent.
        assert_eq!(
            opened["data"]["members"],
            json!([
                {"id":"me","name":"Me","discipline":"eng","isAgent":false},
                {"id":"other","name":"Other","discipline":"design","isAgent":false}
            ])
        );
        let (st_out, out_open) = support::action(
            addr,
            "open_thread",
            Some("outsider-secret"),
            json!({"id": "readable-a"}),
        )
        .await;
        assert_eq!(st_out, 422, "{out_open}");

        // Byte-identical 422 not_found for revoked doc, deleted doc, deleted thread, private DM, and nonexistent id.
        for id in [
            "revoked-00",
            "doc-missing",
            "deleted-t",
            "other-dm",
            "never-existed",
        ] {
            let (st, body) =
                support::action(addr, "open_thread", Some("secret"), json!({"id": id})).await;
            assert_eq!(st, 422, "{id}: {body}");
            assert_eq!(
                body,
                json!({"ok":false,"problems":[{"code":"not_found","message":format!("Thread {id} not found")}]})
            );
        }

        // Revoked private doc is hidden across all search_threads selectors.
        for selector in [
            json!({"ids": ["revoked-00"]}),
            json!({"host": {"kind": "document", "id": "doc-revoked"}}),
            json!({"text": "Beacon Revoked 00"}),
        ] {
            let (st, res) =
                support::action(addr, "search_threads", Some("secret"), selector.clone()).await;
            assert_eq!(st, 200);
            assert_eq!(res["data"], json!([]), "{selector}");
        }

        // system:propagation cannot read document-hosted threads even on public factory documents.
        let (st, sys_open) = support::action(
            addr,
            "open_thread",
            Some("system-secret"),
            json!({"id": "readable-b"}),
        )
        .await;
        assert_eq!(st, 422, "{sys_open}");
        for selector in [
            json!({"ids": ["readable-b"]}),
            json!({"host": {"kind": "document", "id": "doc-public"}}),
            json!({"text": "Beacon Readable B"}),
        ] {
            let (st, res) = support::action(
                addr,
                "search_threads",
                Some("system-secret"),
                selector.clone(),
            )
            .await;
            assert_eq!(st, 200);
            assert_eq!(res["data"], json!([]), "system:propagation {selector}");
        }

        // Non-member on shared team thread matches title, NEVER message content, and open_thread has null hostTitle.
        let (st, title_hit) = support::action(
            addr,
            "search_threads",
            Some("secret"),
            json!({"text": "Beacon Team Channel"}),
        )
        .await;
        assert_eq!(st, 200);
        assert_eq!(title_hit["data"][0]["id"], "team-unjoined");
        assert_eq!(title_hit["data"][0]["matchedMessageId"], Value::Null);
        let (st, msg_miss) = support::action(
            addr,
            "search_threads",
            Some("secret"),
            json!({"text": "unjoined-secret-msg"}),
        )
        .await;
        assert_eq!(st, 200);
        assert_eq!(msg_miss["data"], json!([]));
        let (st, team_open) = support::action(
            addr,
            "open_thread",
            Some("secret"),
            json!({"id": "team-unjoined"}),
        )
        .await;
        assert_eq!(st, 200);
        assert_eq!(team_open["data"]["hostTitle"], Value::Null);

        // `member: "other"` sees readable shared/doc threads with `need` for `other`, hides `other-dm`.
        let (st, other_list) = support::action(
            addr,
            "search_threads",
            Some("secret"),
            json!({"member": "other"}),
        )
        .await;
        assert_eq!(st, 200);
        let other_ids: Vec<_> = other_list["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| (r["id"].as_str().unwrap(), r["need"].clone()))
            .collect();
        assert!(other_ids.contains(&("team-other-only", Value::Null)) == false);
        assert!(other_ids.contains(&("team-other-only", json!("review"))));
        assert!(!other_ids.iter().any(|(id, _)| *id == "other-dm"));
        assert!(!other_ids.iter().any(|(id, _)| id.starts_with("revoked-")));

        // `member` is exact, not substring.
        let (st, sub_member) = support::action(
            addr,
            "search_threads",
            Some("secret"),
            json!({"member": "o"}),
        )
        .await;
        assert_eq!(st, 200);
        assert_eq!(sub_member["data"], json!([]));

        // `host` allows unknown extra keys (non-strict in domain model) and ignores `limit`; `ids` ignores `limit`.
        let (st, host_res) = support::action(
            addr,
            "search_threads",
            Some("secret"),
            json!({"host": {"kind": "team", "id": "t", "extra": true}, "limit": 1}),
        )
        .await;
        assert_eq!(st, 200, "{host_res}");
        assert_eq!(host_res["data"].as_array().unwrap().len(), 2);
        let (st, ids_res) = support::action(
            addr,
            "search_threads",
            Some("secret"),
            json!({"ids": ["readable-a", "readable-b"], "limit": 1}),
        )
        .await;
        assert_eq!(st, 200, "{ids_res}");
        assert_eq!(ids_res["data"].as_array().unwrap().len(), 2);

        // Auth + validation gates.
        assert_eq!(
            support::action(addr, "search_threads", None, json!({}))
                .await
                .0,
            401
        );
        assert_eq!(
            support::action(addr, "search_threads", Some("deployment"), json!({}))
                .await
                .0,
            403
        );
        assert_eq!(
            support::action(
                addr,
                "open_thread",
                Some("deployment"),
                json!({"id": "readable-a"})
            )
            .await
            .0,
            403
        );
        for bad in [
            json!({"extra": 1}),
            json!({"text": ""}),
            json!({"member": ""}),
            json!({"host": {"kind": "team", "id": ""}}),
            json!({"host": {"kind": "invalid", "id": "t"}}),
            json!({"limit": 0}),
            json!({"limit": 51}),
            json!({"limit": 1.5}),
        ] {
            let (st, body) =
                support::action(addr, "search_threads", Some("secret"), bad.clone()).await;
            assert_eq!(st, 400, "{bad}: {body}");
            assert_eq!(body["code"], "VALIDATION_ERROR");
        }
        for bad in [
            json!({}),
            json!({"id": ""}),
            json!({"id": "a", "extra": true}),
        ] {
            let (st, body) =
                support::action(addr, "open_thread", Some("secret"), bad.clone()).await;
            assert_eq!(st, 400, "{bad}: {body}");
            assert_eq!(body["code"], "VALIDATION_ERROR");
        }

        server.abort();
    });
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn title_and_html_fallback_across_over_50_candidates() {
    support::migrated(async |url, schema| {
        let mut seed = String::from(
            r#"
            INSERT INTO documents(id,scope_kind,scope_id,title,body,format,status,version,slot,updated_by,created_at,updated_at) VALUES
              ('doc-ok','factory',NULL,'Public Doc','','markdown','active',1,'ordinary','me','2025','2025');
            INSERT INTO threads(id,participants,created_at,host_kind,host_id,initiator_id,last_active_at,title) VALUES
              ('title-and-msg','["me"]','2025','document','doc-ok','me','2025-01-07','Day 7 plan'),
              ('title-only','["me"]','2025','document','doc-ok','me','2025-01-06','Day 7 notes'),
              ('non-literal','["me"]','2025','document','doc-ok','me','2025-01-05','**Day** 7'),
              ('decoys-html','["me"]','2025','document','doc-ok','me','2025-01-04','Other'),
              ('html-summary','["me"]','2025','document','doc-ok','me','2025-01-03','Other'),
              ('greek','["me"]','2025','document','doc-ok','me','2025-01-02','Other'),
              ('literal-wild','["me"]','2025','document','doc-ok','me','2025-01-01','50%_off\today'),
              ('similar-wild','["me"]','2025','document','doc-ok','me','2025-01-01','500-offtoday');
            "#,
        );
        for (tid, count) in [
            ("title-and-msg", 55),
            ("title-only", 55),
            ("non-literal", 2),
            ("decoys-html", 55),
        ] {
            for i in 0..count {
                seed.push_str(&format!(
                    "INSERT INTO messages(id,sender_id,thread_id,created_at,type,payload,client_key) \
                     VALUES ('{tid}-decoy-{i:02}','me','{tid}','2025-01-01T00:00:00Z','plain',\
                     '{{\"text\":\"<p title=\\\"Day 7 &lt;&amp;&gt;\\\">Other</p>\",\"format\":\"html\"}}','{tid}-decoy-{i:02}');"
                ));
            }
        }
        seed.push_str(
            r#"
            INSERT INTO messages(id,sender_id,thread_id,created_at,type,payload,client_key) VALUES
              ('title-and-msg-answer','me','title-and-msg','2025-01-02T00:00:00Z','answer','{"option":"Day 7"}','title-and-msg-answer'),
              ('decoys-html-match','me','decoys-html','2025-01-02T00:00:00Z','plain','{"text":"<title>&lt;&amp;&gt; Day 7</title>","format":"html"}','decoys-html-match'),
              ('html-summary-match','me','html-summary','2025-01-02T00:00:00Z','plain','{"text":"<meta name=\"description\" content=\"Summary &amp; Day 7\"><title>Other</title>","format":"html"}','html-summary-match'),
              ('greek-match','me','greek','2025-01-02T00:00:00Z','plain','{"text":"<title>ΟΣ</title>","format":"html"}','greek-match');
            "#,
        );
        let (_db, addr, server) = setup_server(url, schema, &seed).await;

        let (st, res) = support::action(
            addr,
            "search_threads",
            Some("secret"),
            json!({"text": "Day 7"}),
        )
        .await;
        assert_eq!(st, 200, "{res}");
        let hits: Vec<_> = res["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| (r["id"].as_str().unwrap(), r["matchedMessageId"].clone()))
            .collect();
        assert_eq!(
            hits,
            vec![
                ("title-and-msg", json!("title-and-msg-answer")),
                ("title-only", Value::Null),
                ("decoys-html", json!("decoys-html-match")),
                ("html-summary", json!("html-summary-match")),
            ]
        );

        // Limit = 1 with >50 decoys stops at the top match without exceeding limit.
        let (st, top1) = support::action(
            addr,
            "search_threads",
            Some("secret"),
            json!({"text": "Day 7", "limit": 1}),
        )
        .await;
        assert_eq!(st, 200);
        assert_eq!(top1["data"].as_array().unwrap().len(), 1);
        assert_eq!(top1["data"][0]["id"], "title-and-msg");
        assert_eq!(top1["data"][0]["matchedMessageId"], "title-and-msg-answer");

        // Limit = 1 when the newest hit is title-only with 55 decoys.
        let (st, title_top1) = support::action(
            addr,
            "search_threads",
            Some("secret"),
            json!({"text": "Day 7 notes", "limit": 1}),
        )
        .await;
        assert_eq!(st, 200);
        assert_eq!(title_top1["data"].as_array().unwrap().len(), 1);
        assert_eq!(title_top1["data"][0]["id"], "title-only");
        assert_eq!(title_top1["data"][0]["matchedMessageId"], Value::Null);

        // Decoded HTML entities & description summary.
        let (st, ent) = support::action(
            addr,
            "search_threads",
            Some("secret"),
            json!({"text": "<&>"}),
        )
        .await;
        assert_eq!(st, 200);
        assert_eq!(ent["data"].as_array().unwrap().len(), 1);
        assert_eq!(ent["data"][0]["id"], "decoys-html");
        assert_eq!(ent["data"][0]["matchedMessageId"], "decoys-html-match");

        let (st, sum) = support::action(
            addr,
            "search_threads",
            Some("secret"),
            json!({"text": "Summary & Day 7"}),
        )
        .await;
        assert_eq!(st, 200);
        assert_eq!(sum["data"].as_array().unwrap().len(), 1);
        assert_eq!(sum["data"][0]["id"], "html-summary");
        assert_eq!(sum["data"][0]["matchedMessageId"], "html-summary-match");

        // Unicode final sigma case folding in HTML title.
        let (st, gr) = support::action(
            addr,
            "search_threads",
            Some("secret"),
            json!({"text": "ος"}),
        )
        .await;
        assert_eq!(st, 200);
        assert_eq!(gr["data"].as_array().unwrap().len(), 1);
        assert_eq!(gr["data"][0]["id"], "greek");
        assert_eq!(gr["data"][0]["matchedMessageId"], "greek-match");

        // Literal %, _, \ in title search.
        for q in ["50%", "_off", "\\today"] {
            let (st, res) =
                support::action(addr, "search_threads", Some("secret"), json!({"text": q})).await;
            assert_eq!(st, 200);
            assert_eq!(res["data"].as_array().unwrap().len(), 1, "{q}");
            assert_eq!(res["data"][0]["id"], "literal-wild", "{q}");
        }

        server.abort();
    });
}
