use crate::support;
use serde_json::json;
use tokio::net::TcpListener;
#[test]
#[ignore = "requires disposable PostgreSQL"]
fn search_categories() {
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
         INSERT INTO users(id,name,kind,role,status,created_at,key_hash) VALUES ('agent','Writer','ai','agent','active','2025',encode(sha256('runner-secret'),'hex'));",
    )
    .await
    .unwrap();
    let db = std::sync::Arc::new(tokio::sync::RwLock::new(db));
    let inbox = hyperidle_server::Inbox::new(db.clone());
    let app = hyperidle_server::router(inbox.clone(), "deployment", "1").unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(hyperidle_server::serve(listener, app));
    let get = async |q: &str| {
        support::raw_path(
            addr,
            "GET",
            &format!("/api/search?q={q}"),
            &[("X-API-Key", "secret")],
            "",
        )
        .await
    };
    assert_eq!(get("%20").await.0, 400);

    // A search waiting for a reader must give up its place when its window closes.
    {
        use tokio::{
            io::AsyncWriteExt,
            time::{Duration, timeout},
        };
        let held = db.read().await;
        let mut window = tokio::net::TcpStream::connect(addr).await.unwrap();
        window
            .write_all(
                b"GET /api/search?q=notes HTTP/1.1\r\nHost: localhost\r\nX-API-Key: secret\r\n\r\n",
            )
            .await
            .unwrap();
        let wait = Duration::from_secs(2);
        timeout(wait, async {
            while db.try_read().is_ok() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("search never queued");
        drop(window);
        drop(
            timeout(wait, db.read())
                .await
                .expect("abandoned search still queued"),
        );
        drop(held);
    }
    db.read().await.batch_execute(r###"
 INSERT INTO threads(id,participants,created_at,host_kind,host_id,initiator_id,last_active_at,title) VALUES
 ('a','["me"]','2025','team','t','me','2025','Notes'),
 ('b','["me"]','2025','factory','f','me','2025',NULL),
 ('c','["other"]','2025','team','t','other','2026','Notes hidden');
 INSERT INTO messages(client_key,id,sender_id,thread_id,created_at,type,payload) VALUES
 ('a1','a1','me','a','2025','plain','{"text":"## Notes for **May**"}'),
 ('b0','b0','me','b','2024','plain','{"text":"Private","redacted":true}'),
 ('b1','b1','me','b','2025','plain','{"format":"html","text":"<title>Notes &amp; more</title>"}'),
 ('c1','c1','other','c','2025','plain','{"text":"Notes hidden"}');
 INSERT INTO tasks(id,team_id,title,state,thread_id,created_at,updated_at) VALUES ('work','t','Notes','accepted','a','2025','2025');
 INSERT INTO documents(status,id,title,body,format,scope_kind,scope_id,updated_by,created_at,updated_at,parent_kind,parent_id) VALUES
 ('active','doc','Notes','A note','markdown','team','t','me','2025','2025',NULL,NULL),
 ('active','page','Notes app','<title>Notes app</title>','html','team','t','me','2025','2025','task','work'),
 ('active','private','Notes hidden','Hidden','markdown','user','other','other','2025','2025',NULL,NULL);
 "###).await.unwrap();
    let (status, v) = get("%20Notes%20").await;
    assert_eq!(status, 200, "{v}");
    // A client that half-closes its send half after sending a search still gets its answer.
    {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
        s.write_all(
            b"GET /api/search?q=Notes HTTP/1.1\r\nHost: localhost\r\nX-API-Key: secret\r\nConnection: close\r\n\r\n",
        )
        .await
        .unwrap();
        s.shutdown().await.unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).await.unwrap();
        assert!(out.starts_with("HTTP/1.1 200 "), "{out}");
    }
    assert!(!v.to_string().contains("hidden"));
    assert_eq!(v["conversations"][0]["snippet"], "Notes for May");
    assert_eq!(v["conversations"][1]["title"], "Notes & more");
    assert_eq!(v["work"][0]["team"], "Team");
    assert_eq!(v["documents"][0]["id"], "doc");
    assert_eq!(v["apps"][0]["on"], json!({"kind":"task","id":"work"}));
    assert_eq!(v["apps"][1]["id"], "b1");
    assert_eq!(v["apps"][1]["on"], json!({"kind":"thread","id":"b"}));
    let opened = support::action(
        addr,
        "open_task",
        Some("secret"),
        json!({"id":v["apps"][0]["on"]["id"]}),
    )
    .await;
    assert_eq!(opened.1["data"]["task"]["title"], "Notes");
    server.abort();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn search_pagination_privacy_ordering_html_and_excerpts() {
    support::migrated(exercise_edge_cases);
}

async fn exercise_edge_cases(url: &str, schema: &str) {
    let (db, conn) = url
        .parse::<tokio_postgres::Config>()
        .unwrap()
        .dbname(schema)
        .connect(tokio_postgres::NoTls)
        .await
        .unwrap();
    tokio::spawn(conn);

    let mut seed = String::from(
        r###"SET search_path=public;
        INSERT INTO users(id,name,kind,role,status,created_at,key_hash,owner_user_id) VALUES
          ('me','Me','human','member','active','2025',encode(sha256('secret'),'hex'),NULL),
          ('other','Other','human','member','active','2025',encode(sha256('other-secret'),'hex'),NULL),
          ('my-agent','My Agent','ai','agent','active','2025',NULL,'me');
        INSERT INTO teams(id,name,created_at,is_global) VALUES ('t','Alpha Team','2025',false);
        INSERT INTO documents(id,scope_kind,scope_id,title,body,format,status,version,slot,parent_kind,parent_id,updated_by,created_at,updated_at) VALUES
          ('doc-revoked','user','other','Revoked Doc','','markdown','active',1,'ordinary',NULL,NULL,'other','2025','2025'),
          ('doc-owned','user','my-agent','Owned Agent Doc','Contains #42 and zebra_100%','markdown','active',1,'ordinary',NULL,NULL,'my-agent','2025','2025-01-03'),
          ('doc-private-other','user','other','Other Private','zebra_100% hidden','markdown','active',1,'ordinary',NULL,NULL,'other','2025','2025-01-09'),
          ('doc-app-standalone','team','t','Standalone App','<title>Standalone #42</title><meta name="description" content="Standalone &lt;&amp;&gt;">','html','active',1,'ordinary',NULL,NULL,'me','2025','2025-01-04'),
          ('doc-app-thread','team','t','Thread App','<title>Thread App</title><meta name="description" content="zebra_100% app">','html','active',1,'ordinary','thread','read-a','me','2025','2025-01-05');

        INSERT INTO threads(id,participants,created_at,host_kind,host_id,initiator_id,last_active_at,title,deleted_at) VALUES
          ('read-a','["me"]','2025','document','doc-owned','me','2025-01-01','Launch 100%_ready #42',NULL),
          ('read-b','["me"]','2025','team','t','me','2025-01-01','Launch 100%_ready #42',NULL),
          ('read-c','["me"]','2025','factory','f','me','2025-01-01',NULL,NULL),
          ('non-member','["other"]','2025','team','t','other','2026-01-01','Launch 100%_ready #42',NULL),
          ('deleted-th','["me"]','2025','team','t','me','2026-01-01','Launch 100%_ready #42','2025-01-02'),
          ('bad-part','["me",42]','2025','team','t','me','2026-01-01','Launch 100%_ready #42',NULL),
          ('literal-md','["me"]','2025','team','t','me','2025-01-09','**Day** 7',NULL),
          ('title-and-msg','["me"]','2025','team','t','me','2025-01-08','Day 7 plan',NULL),
          ('title-only','["me"]','2025','team','t','me','2025-01-07','Day 7 notes',NULL),
          ('struct-th','["me"]','2025','team','t','me','2025-01-06',NULL,NULL),
          ('greek-th','["me"]','2025','team','t','me','2025-01-05',NULL,NULL);

        INSERT INTO messages(id,client_key,sender_id,thread_id,created_at,type,payload,deleted_at,redacted_at) VALUES
          ('read-c-redacted','read-c-redacted','me','read-c','2024-01-01','plain','{"text":"removedonly","redacted":true}',NULL,NULL),
          ('read-c-col-redacted','read-c-col-redacted','me','read-c','2024-01-02','plain','{"text":"removedonly"}',NULL,'2024-01-03'),
          ('read-c-deleted','read-c-deleted','me','read-c','2024-01-03','plain','{"text":"removedonly"}','2024-01-04',NULL),
          ('read-c-malformed','read-c-malformed','me','read-c','2024-01-04','plain','{"text":"brokenonly"',NULL,NULL),
          ('read-c-first','read-c-first','me','read-c','2024-12-31','plain','{"text":"First live message for read-c"}',NULL,NULL),
          ('read-c-hash','read-c-hash','me','read-c','2025-01-01','plain','{"text":"Follow-up #42 and zebra_100%"}',NULL,NULL),
          ('read-c-app','read-c-app','me','read-c','2025-01-02','plain','{"format":"html","text":"<title>App &lt;&amp;&gt;</title><meta name=\"description\" content=\"zebra_100% &lt;&amp;&gt;\"><script>codeonly()</script>"}',NULL,NULL),
          ('read-c-notitle-app','read-c-notitle-app','me','read-c','2025-01-01','plain','{"format":"html","text":"<meta name=\"description\" content=\"untitled-app-needle\">"}',NULL,NULL),
          ('read-c-str-redacted','read-c-str-redacted','me','read-c','2025-01-03','plain','{"text":"string-redacted-visible","redacted":"true"}',NULL,NULL),
          ('md-html','md-html','me','literal-md','2025-01-01','plain','{"format":"html","text":"<title>**Day** 7</title>"}',NULL,NULL),
          ('struct-q','struct-q','me','struct-th','2025-01-01','questionnaire','{"title":"Day 7","question":"**Day** 7?","options":["hidden-opt"]}',NULL,NULL),
          ('struct-a','struct-a','me','struct-th','2025-01-02','answer','{"option":"Picked answer","resolvesMessageId":"hidden-ref"}',NULL,NULL),
          ('struct-a2','struct-a2','me','struct-th','2025-01-03','answer','{"option":"","text":"Fallback answer"}',NULL,NULL),
          ('struct-r','struct-r','me','struct-th','2025-01-04','review','{"title":"Release review","reasoning":["hidden-reason"]}',NULL,NULL),
          ('struct-v','struct-v','me','struct-th','2025-01-05','verdict','{"note":"Fix header"}',NULL,NULL),
          ('greek-app','greek-app','me','greek-th','2025-01-01','plain','{"format":"html","text":"<title>ΟΣ</title>"}',NULL,NULL);

        INSERT INTO tasks(id,team_id,title,description,state,thread_id,created_at,updated_at) VALUES
          ('tk-sub','t','We need hyper drive later','','in_progress','read-b','2025-02-01','2025-02-01'),
          ('tk-prefix','t','Hyper drive early','','in_progress','read-b','2025-01-01','2025-01-01'),
          ('tk-killed','t','Hyper drive killed','','killed','read-b','2025-01-02','2025-01-02'),
          ('tk-tie-b','t','Hyper drive tie B','','in_progress','read-b','2025-01-03','2025-01-03'),
          ('tk-tie-a','t','Hyper drive tie A','','in_progress','read-b','2025-01-03','2025-01-03'),
          ('tk-extra','t','Hyper drive sixth','','in_progress','read-b','2024-01-01','2024-01-01');
        "###,
    );

    // 55 revoked private-document threads ahead of readable threads (stale membership for `me`).
    for i in 0..55 {
        seed.push_str(&format!(
            "INSERT INTO threads(id,participants,created_at,host_kind,host_id,initiator_id,last_active_at,title) \
             VALUES ('revoked-{i:02}','[\"me\",\"other\"]','2025','document','doc-revoked','other','2025-03-01','Revoked zebra_100%');\
             INSERT INTO messages(id,client_key,sender_id,thread_id,created_at,type,payload) VALUES \
             ('rev-m-{i:02}-1','rev-m-{i:02}-1','me','revoked-{i:02}','2025-03-01T00:00:00Z','plain','{{\"text\":\"zebra_100%\"}}'),\
             ('rev-m-{i:02}-2','rev-m-{i:02}-2','me','revoked-{i:02}','2025-03-02T00:00:00Z','plain','{{\"format\":\"html\",\"text\":\"<title>zebra_100%</title>\"}}');"
        ));
    }

    // 55 decoy HTML messages in title-and-msg and title-only, plus real match #56 in title-and-msg.
    for tid in ["title-and-msg", "title-only"] {
        for i in 0..55 {
            seed.push_str(&format!(
                "INSERT INTO messages(id,client_key,sender_id,thread_id,created_at,type,payload) \
                 VALUES ('{tid}-decoy-{i:02}','{tid}-decoy-{i:02}','me','{tid}','2025-01-01T00:00:{i:02}Z','plain',\
                 '{{\"format\":\"html\",\"text\":\"<title>Other</title><script>Day 7</script>\"}}');"
            ));
        }
    }
    seed.push_str(
        "INSERT INTO messages(id,client_key,sender_id,thread_id,created_at,type,payload) \
         VALUES ('title-and-msg-real','title-and-msg-real','me','title-and-msg','2025-01-02T00:00:00Z','answer','{\"option\":\"Day 7\"}');",
    );

    // 55 matching messages with increasing timestamps in read-a for "#42" so pagination must skip read-a.
    for i in 0..55 {
        seed.push_str(&format!(
            "INSERT INTO messages(id,client_key,sender_id,thread_id,created_at,type,payload) \
             VALUES ('repeat-{i:02}','repeat-{i:02}','me','read-a','2025-01-01T00:{i:02}:00Z','plain','{{\"text\":\"Repeat #42 item {i}\"}}');"
        ));
    }

    // 55 decoy HTML app messages ahead of read-c-app for "<&>" / "zebra_100%".
    for i in 0..55 {
        seed.push_str(&format!(
            "INSERT INTO messages(id,client_key,sender_id,thread_id,created_at,type,payload) \
             VALUES ('app-decoy-{i:02}','app-decoy-{i:02}','me','read-b','2025-02-01T00:00:00Z','plain',\
             '{{\"format\":\"html\",\"text\":\"<title>Decoy</title><script>zebra_100% &lt;&amp;&gt;</script>\"}}');"
        ));
    }

    db.batch_execute(&seed).await.unwrap();

    let db = std::sync::Arc::new(tokio::sync::RwLock::new(db));
    let app = hyperidle_server::router(hyperidle_server::Inbox::new(db.clone()), "deployment", "1")
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(hyperidle_server::serve(listener, app));

    let get = async |path: &str, key: Option<&str>| {
        let headers: Vec<(&str, &str)> = key.map(|k| vec![("X-API-Key", k)]).unwrap_or_default();
        support::raw_path(addr, "GET", path, &headers, "").await
    };

    // Auth & query validation (including supplementary characters).
    assert_eq!(get("/api/search?q=test", None).await.0, 401);
    assert_eq!(get("/api/search", Some("secret")).await.0, 400);
    assert_eq!(get("/api/search?q=", Some("secret")).await.0, 400);
    assert_eq!(
        get(
            &format!("/api/search?q={}", "a".repeat(201)),
            Some("secret")
        )
        .await
        .0,
        400
    );
    assert_eq!(
        get(
            &format!("/api/search?q={}", "a".repeat(200)),
            Some("secret")
        )
        .await
        .0,
        200
    );
    for (count, status) in [(200, 200), (201, 400)] {
        let emojis = "%F0%9F%98%80".repeat(count);
        assert_eq!(
            get(&format!("/api/search?q={emojis}"), Some("secret"))
                .await
                .0,
            status
        );
    }

    // Deployment key returns 200 with no private conversations/apps, but finds public work.
    let (st, dep) = get("/api/search?q=Hyper%20drive", Some("deployment")).await;
    assert_eq!(st, 200, "{dep}");
    assert_eq!(dep["conversations"], json!([]));
    assert_eq!(dep["apps"], json!([]));
    assert_eq!(dep["work"].as_array().unwrap().len(), 5);

    // Work ordering: prefix > word-boundary, created_at DESC, id ASC, includes killed, capped at 5.
    let (st, w) = get("/api/search?q=Hyper%20drive", Some("secret")).await;
    assert_eq!(st, 200, "{w}");
    let work_ids: Vec<_> = w["work"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        work_ids,
        vec!["tk-tie-a", "tk-tie-b", "tk-killed", "tk-prefix", "tk-extra"]
    );

    // Markdown-stripped query "#42" preserves literal excerpts across conversations, docs, and apps;
    // >50 repeated messages in read-a do not crowd out read-b and read-c; tied last_active_at orders by id ASC.
    let (st, hash) = get("/api/search?q=%2342", Some("secret")).await;
    assert_eq!(st, 200, "{hash}");
    let convs = hash["conversations"].as_array().unwrap();
    assert_eq!(
        convs
            .iter()
            .map(|c| (c["id"].as_str().unwrap(), c["snippet"].as_str().unwrap()))
            .collect::<Vec<_>>(),
        vec![
            ("read-a", "Repeat #42 item 0"),
            ("read-b", "Launch 100%_ready #42"),
            ("read-c", "Follow-up #42 and zebra_100%"),
        ]
    );
    assert_eq!(
        hash["conversations"][2]["title"],
        "First live message for read-c"
    );
    assert_eq!(hash["documents"][0]["id"], "doc-owned");
    assert_eq!(
        hash["documents"][0]["snippet"],
        "Contains #42 and zebra_100%"
    );
    assert_eq!(hash["apps"][0]["id"], "doc-app-standalone");
    assert_eq!(hash["apps"][0]["on"], serde_json::Value::Null);
    assert_eq!(hash["apps"][0]["team"], "Alpha Team");

    // HTML entity "<&>" (contains stripped `>`) works for both conversations and apps across >50 decoys.
    let (st, ent) = get("/api/search?q=%3C%26%3E", Some("secret")).await;
    assert_eq!(st, 200, "{ent}");
    assert_eq!(ent["conversations"][0]["id"], "read-c");
    assert_eq!(ent["conversations"][0]["snippet"], "zebra_100% <&>");
    let app_ids: Vec<_> = ent["apps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| {
            (
                a["kind"].as_str().unwrap(),
                a["id"].as_str().unwrap(),
                a["title"].as_str().unwrap(),
                a["snippet"].as_str().unwrap(),
                a["on"].clone(),
            )
        })
        .collect();
    assert_eq!(
        app_ids,
        vec![(
            "message",
            "read-c-app",
            "App <&>",
            "zebra_100% <&>",
            json!({"kind": "thread", "id": "read-c"}),
        )]
    );

    // >50 revoked document threads ahead of readable threads are skipped in both conversations and apps;
    // private doc owned by other is hidden; owned-agent doc is visible.
    let (st, z) = get("/api/search?q=zebra_100%25", Some("secret")).await;
    assert_eq!(st, 200, "{z}");
    assert!(!z.to_string().contains("revoked"));
    assert!(!z.to_string().contains("doc-private-other"));
    assert_eq!(z["conversations"][0]["id"], "read-c");
    assert_eq!(z["documents"][0]["id"], "doc-owned");
    assert_eq!(z["apps"][0]["id"], "doc-app-thread");
    assert_eq!(
        z["apps"][0]["on"],
        json!({"kind": "thread", "id": "read-a"})
    );
    assert_eq!(z["apps"][1]["id"], "read-c-app");

    // A hit is the first message or title with something to show, markdown marks dropped:
    // an app named **Day** 7 is shown for "Day 7", a questionnaire's title is not searched.
    let (st, day) = get("/api/search?q=Day%207", Some("secret")).await;
    assert_eq!(st, 200, "{day}");
    let day_convs: Vec<_> = day["conversations"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| (c["id"].as_str().unwrap(), c["snippet"].as_str().unwrap()))
        .collect();
    assert_eq!(
        day_convs,
        vec![
            ("literal-md", "Day 7"),
            ("title-and-msg", "Day 7 plan"),
            ("title-only", "Day 7 notes"),
        ]
    );

    // Untitled HTML app message falls back to "An app".
    let (st, notitle) = get("/api/search?q=untitled-app-needle", Some("secret")).await;
    assert_eq!(st, 200, "{notitle}");
    assert_eq!(notitle["apps"][0]["title"], "An app");
    assert_eq!(notitle["apps"][0]["snippet"], "untitled-app-needle");

    // Structured message types, string redacted:"true" visible, Greek final sigma, and hidden fields/redacted/malformed/wildcards excluded.
    // Only a message's text is searched: not an answer's option, a review's title or a verdict's note.
    for q in [
        "Fallback%20answer",
        "string-redacted-visible",
        "%CE%BF%CF%82",
    ] {
        let (st, r) = get(&format!("/api/search?q={q}"), Some("secret")).await;
        assert_eq!(st, 200, "{q}: {r}");
        assert!(r["conversations"][0]["id"].is_string(), "{q}: {r}");
    }
    for q in [
        "Picked%20answer",
        "Release%20review",
        "Fix%20header",
        "removedonly",
        "brokenonly",
        "codeonly",
        "hidden-opt",
        "hidden-ref",
        "hidden-reason",
        "100__ready",
    ] {
        let (st, r) = get(&format!("/api/search?q={q}"), Some("secret")).await;
        assert_eq!(st, 200, "{q}: {r}");
        assert_eq!(r["conversations"], json!([]), "{q}: {r}");
        assert_eq!(r["apps"], json!([]), "{q}: {r}");
    }

    server.abort();
}
