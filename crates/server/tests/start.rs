#[path = "support/sockets.rs"]
mod sockets;
mod support;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sockets::{expect_no_ws, next_ws, ws_connect};
use std::net::SocketAddr;
use support::{action, raw_path};

async fn serve(
    url: &str,
    schema: &str,
) -> (
    std::sync::Arc<tokio::sync::RwLock<tokio_postgres::Client>>,
    SocketAddr,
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
    let db = std::sync::Arc::new(tokio::sync::RwLock::new(db));
    let app =
        hyperidle_server::router(hyperidle_server::Inbox::new(db.clone()), "secret", "1").unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (db, addr, server)
}

#[test]
#[ignore = "needs disposable PostgreSQL"]
fn first_start() {
    support::migrated(exercise_first_start)
}

#[test]
#[ignore = "needs disposable PostgreSQL"]
fn existing_human_and_validation_boundaries() {
    support::migrated(exercise_boundaries)
}

async fn exercise_first_start(url: &str, schema: &str) {
    let (db, a, server) = serve(url, schema).await;
    let (_, b, second) = serve(url, schema).await;
    let post = async |addr, key: Option<&str>, body: &str| {
        let headers: Vec<(&str, &str)> = key.into_iter().map(|k| ("X-API-Key", k)).collect();
        raw_path(addr, "POST", "/api/start", &headers, body).await
    };

    // System actor and a pre-existing bound AI agent do not count as a human,
    // and the bound AI key itself is refused with 409 without hijacking start.
    db.read()
        .await
        .batch_execute(
            "INSERT INTO users(id,name,kind,role,status,created_at,key_hash) VALUES
               ('system:propagation','HyperIdle','ai','system','active','2025',NULL),
               ('ai-watch','Watcher','ai','agent','active','2025',encode(sha256('agent-secret'),'hex'));",
        )
        .await
        .unwrap();

    // Auth and method gates on /api/start before start.
    assert_eq!(
        post(a, None, r#"{"name":"Ada","company":"Northwind"}"#)
            .await
            .0,
        401
    );
    assert_eq!(
        post(a, Some("   "), r#"{"name":"Ada","company":"Northwind"}"#)
            .await
            .0,
        401
    );
    assert_eq!(
        post(a, Some("wrong"), r#"{"name":"Ada","company":"Northwind"}"#)
            .await
            .0,
        401
    );
    assert_eq!(
        raw_path(
            a,
            "POST",
            "/api/start",
            &[("X-API-Key", "secret"), ("X-API-Key", "secret")],
            r#"{"name":"Ada","company":"Northwind"}"#,
        )
        .await
        .0,
        401
    );
    assert_eq!(raw_path(a, "GET", "/api/start", &[], "").await.0, 401);
    assert_eq!(
        raw_path(a, "GET", "/api/start", &[("X-API-Key", "secret")], "")
            .await
            .0,
        404
    );

    // Unbound deployment key before start: health has empty userId, open_user has null user.
    let pre_health = raw_path(a, "GET", "/api/health/auth", &[("X-API-Key", "secret")], "").await;
    assert_eq!(
        (pre_health.0, pre_health.1["userId"].as_str()),
        (200, Some(""))
    );
    let pre_open = action(a, "open_user", Some("secret"), json!({})).await;
    assert_eq!(
        (pre_open.0, pre_open.1["data"]["user"].clone()),
        (200, Value::Null)
    );

    // Watch WS topics as the bound AI agent to verify rollback emits nothing and commit strips title.
    let mut watch_ws = ws_connect(a, "agent-secret", &["users", "conversations"]).await;

    // Validation failures (400 VALIDATION_ERROR) and oversized body (413 PAYLOAD_TOO_LARGE JSON).
    let expected_400 =
        json!({"error":"Give your name and your company's name.","code":"VALIDATION_ERROR"});
    let over_80 = "a".repeat(81);
    let over_80_emoji = "😀".repeat(81);
    for bad in [
        "".to_owned(),
        "{".to_owned(),
        "null".to_owned(),
        "[]".to_owned(),
        "{}".to_owned(),
        r#"{"name":"Ada"}"#.to_owned(),
        r#"{"company":"Northwind"}"#.to_owned(),
        r#"{"name":" \t\u00a0\ufeff ","company":"Northwind"}"#.to_owned(),
        r#"{"name":"Ada","company":"   "}"#.to_owned(),
        r#"{"name":123,"company":"Northwind"}"#.to_owned(),
        r#"{"name":"Ada","company":null}"#.to_owned(),
        json!({"name": over_80, "company": "Northwind"}).to_string(),
        json!({"name": "Ada", "company": over_80}).to_string(),
        json!({"name": over_80_emoji, "company": "Northwind"}).to_string(),
    ] {
        let res = post(a, Some("secret"), &bad).await;
        assert_eq!((res.0, &res.1), (400, &expected_400), "bad body: {bad}");
    }
    let socket = tokio::net::TcpStream::connect(a).await.unwrap();
    let (mut rx, mut tx) = socket.into_split();
    let writer = tokio::spawn(async move {
        let header = "POST /api/start HTTP/1.1\r\nHost: localhost\r\nX-API-Key: secret\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n";
        let _ = tokio::io::AsyncWriteExt::write_all(&mut tx, header.as_bytes()).await;
        let chunk = [b' '; 65_536];
        for _ in 0..32 {
            let _ = tokio::io::AsyncWriteExt::write_all(&mut tx, b"10000\r\n").await;
            let _ = tokio::io::AsyncWriteExt::write_all(&mut tx, &chunk).await;
            let _ = tokio::io::AsyncWriteExt::write_all(&mut tx, b"\r\n").await;
        }
        let _ = tokio::io::AsyncWriteExt::write_all(&mut tx, b"1\r\n \r\n").await;
        let _ = tokio::io::AsyncWriteExt::flush(&mut tx).await;
    });
    let mut raw_413 = String::new();
    let _ = tokio::io::AsyncReadExt::read_to_string(&mut rx, &mut raw_413).await;
    let _ = writer.await;
    let (head_413, body_413) = raw_413
        .split_once("\r\n\r\n")
        .unwrap_or_else(|| panic!("expected HTTP 413 response, got {raw_413:?}"));
    assert_eq!(head_413.split_whitespace().nth(1), Some("413"));
    assert_eq!(
        serde_json::from_str::<Value>(body_413)
            .unwrap_or_else(|e| panic!("non-JSON 413: {e}: {body_413:?}")),
        json!({"error":"Request body too large","code":"PAYLOAD_TOO_LARGE"})
    );

    // Bound AI agent key cannot start the workspace even while zero humans exist.
    let (st, agent_start) = post(
        a,
        Some("agent-secret"),
        r#"{"name":"Bot","company":"Bots"}"#,
    )
    .await;
    assert_eq!(
        (st, agent_start),
        (
            409,
            json!({"error":"HyperIdle has already started here.","code":"CONFLICT"})
        )
    );
    expect_no_ws(&mut watch_ws).await;

    // Rollback on thread creation failure: reverts user, team, user_teams, follows, changes,
    // leaves deployment key unbound, leaks no DB details, and emits zero WS frames.
    let body_a = r#"{"name":" Ada ","company":" Northwind "}"#;
    let body_b = r#"{"name":" Ben ","company":" Southwind "}"#;
    db.read()
        .await
        .batch_execute("ALTER TABLE threads ADD CONSTRAINT fail_start CHECK(false) NOT VALID")
        .await
        .unwrap();
    let (st, err_body) = post(a, Some("secret"), body_a).await;
    assert_eq!(
        (st, err_body),
        (503, json!({"error":"Workspace unavailable"}))
    );
    assert_eq!(
        db.read()
            .await
            .query_one(
                "SELECT
                   (SELECT count(*) FROM users WHERE kind='human'),
                   (SELECT count(*) FROM teams),
                   (SELECT count(*) FROM user_teams),
                   (SELECT count(*) FROM follows),
                   (SELECT count(*) FROM threads),
                   (SELECT count(*) FROM changes)",
                &[],
            )
            .await
            .map(|r| (
                r.get::<_, i64>(0),
                r.get::<_, i64>(1),
                r.get::<_, i64>(2),
                r.get::<_, i64>(3),
                r.get::<_, i64>(4),
                r.get::<_, i64>(5),
            ))
            .unwrap(),
        (0, 0, 0, 0, 0, 0)
    );
    assert_eq!(
        raw_path(a, "GET", "/api/health/auth", &[("X-API-Key", "secret")], "")
            .await
            .1["userId"],
        ""
    );
    expect_no_ws(&mut watch_ws).await;
    db.read()
        .await
        .batch_execute("ALTER TABLE threads DROP CONSTRAINT fail_start")
        .await
        .unwrap();

    // Rollback on key binding failure: reverts user, team, follows, changes cleanly.
    db.read()
        .await
        .batch_execute("ALTER TABLE users ADD CONSTRAINT fail_key CHECK(kind<>'human' OR key_hash IS NULL) NOT VALID")
        .await
        .unwrap();
    let (st, err_body) = post(a, Some("secret"), body_a).await;
    assert_eq!(
        (st, err_body),
        (503, json!({"error":"Workspace unavailable"}))
    );
    assert_eq!(
        db.read()
            .await
            .query_one(
                "SELECT (SELECT count(*) FROM users WHERE kind='human'), (SELECT count(*) FROM teams), (SELECT count(*) FROM changes)",
                &[],
            )
            .await
            .map(|r| (r.get::<_, i64>(0), r.get::<_, i64>(1), r.get::<_, i64>(2)))
            .unwrap(),
        (0, 0, 0)
    );
    expect_no_ws(&mut watch_ws).await;
    db.read()
        .await
        .batch_execute("ALTER TABLE users DROP CONSTRAINT fail_key")
        .await
        .unwrap();

    // Atomic single winner across two separate server connections racing distinct payloads.
    let (x, y) = tokio::join!(
        post(a, Some("secret"), body_a),
        post(b, Some("secret"), body_b)
    );
    let a_won = x.0 == 200;
    let (ok, conflict, expected_name, expected_company) = if a_won {
        (x, y, "Ada", "Northwind")
    } else {
        (y, x, "Ben", "Southwind")
    };
    assert_eq!(ok.0, 200, "{ok:?}");
    assert_eq!(
        conflict,
        (
            409,
            json!({"error":"HyperIdle has already started here.","code":"CONFLICT"})
        )
    );
    let thread_id = ok.1["threadId"].as_str().unwrap().to_owned();
    assert_eq!(ok.1, json!({"threadId": thread_id}));

    // Health key binding resolves to the new founder; only SHA-256 hash is stored.
    let expected_hash = format!("{:x}", Sha256::digest(b"secret"));
    let health = raw_path(a, "GET", "/api/health/auth", &[("X-API-Key", "secret")], "").await;
    assert_eq!(health.0, 200);
    let user_id = health.1["userId"].as_str().unwrap().to_owned();
    assert!(!user_id.is_empty());

    // Exact DB state: 1 founder human, 1 global team with founder as default runner,
    // 4 default follows, 1 private thread titled "Getting started", 0 messages, 0 docs, 0 runs.
    let row = db
        .read()
        .await
        .query_one(
            "SELECT u.id, u.name, u.role, u.key_hash, g.id, g.name, g.is_global, ut.is_default_runner,
                    t.id, t.host_kind, t.host_id, t.initiator_id, t.participants, t.title
             FROM users u
             JOIN user_teams ut ON ut.user_id = u.id
             JOIN teams g ON g.id = ut.team_id
             JOIN threads t ON t.initiator_id = u.id
             WHERE u.kind = 'human'",
            &[],
        )
        .await
        .unwrap();
    assert_eq!(row.get::<_, &str>(0), user_id);
    assert_eq!(row.get::<_, &str>(1), expected_name);
    assert_eq!(row.get::<_, &str>(2), "founder");
    assert_eq!(row.get::<_, &str>(3), expected_hash);
    let team_id = row.get::<_, String>(4);
    assert_eq!(row.get::<_, &str>(5), expected_company);
    assert!(row.get::<_, bool>(6));
    assert!(row.get::<_, bool>(7));
    assert_eq!(row.get::<_, &str>(8), thread_id);
    assert_eq!(row.get::<_, &str>(9), "user");
    assert_eq!(row.get::<_, &str>(10), user_id);
    assert_eq!(row.get::<_, &str>(11), user_id);
    assert_eq!(
        serde_json::from_str::<Value>(row.get::<_, &str>(12)).unwrap(),
        json!([user_id])
    );
    assert_eq!(row.get::<_, &str>(13), "Getting started");

    let counts = db
        .read()
        .await
        .query_one(
            "SELECT
               (SELECT count(*) FROM users WHERE kind='human'),
               (SELECT count(*) FROM users WHERE kind='ai' AND role<>'system' AND id<>'ai-watch'),
               (SELECT count(*) FROM teams),
               (SELECT count(*) FROM threads),
               (SELECT count(*) FROM messages),
               (SELECT count(*) FROM documents),
               (SELECT count(*) FROM follows WHERE user_id=$1)",
            &[&user_id],
        )
        .await
        .unwrap();
    assert_eq!(
        (
            counts.get::<_, i64>(0),
            counts.get::<_, i64>(1),
            counts.get::<_, i64>(2),
            counts.get::<_, i64>(3),
            counts.get::<_, i64>(4),
            counts.get::<_, i64>(5),
            counts.get::<_, i64>(6),
        ),
        (1, 0, 1, 1, 0, 0, 4)
    );

    // Audit changes: user.created uses changeActor = founder (not ""), role = "founder",
    // thread.created uses actor = founder; neither leaks the raw key or key_hash.
    let user_change = db
        .read()
        .await
        .query_one(
            "SELECT actor, \"after\" FROM changes WHERE object='user' AND object_id=$1 AND kind='created'",
            &[&user_id],
        )
        .await
        .unwrap();
    assert_eq!(user_change.get::<_, &str>(0), user_id);
    let user_after_raw: &str = user_change.get(1);
    assert!(!user_after_raw.contains("secret") && !user_after_raw.contains(&expected_hash));
    let user_after: Value = serde_json::from_str(user_after_raw).unwrap();
    assert_eq!(user_after["role"], "founder");
    assert_eq!(user_after["name"], expected_name);
    assert_eq!(user_after["teamIds"], json!([team_id]));

    let thread_change = db
        .read()
        .await
        .query_one(
            "SELECT actor, \"after\" FROM changes WHERE object='thread' AND object_id=$1 AND kind='created'",
            &[&thread_id],
        )
        .await
        .unwrap();
    assert_eq!(thread_change.get::<_, &str>(0), user_id);
    let thread_after_raw: &str = thread_change.get(1);
    assert!(!thread_after_raw.contains("secret") && !thread_after_raw.contains(&expected_hash));

    // WS watcher on server `a` gets content-free users update and title-stripped conversations event
    // when server `a` won (live broadcast is per-server inbox); never leaks title or key.
    if a_won {
        let u_evt = next_ws(&mut watch_ws).await;
        assert_eq!(u_evt, json!({"type":"update","topic":"users"}));
        let t_evt = next_ws(&mut watch_ws).await;
        assert_eq!(t_evt["topic"], "conversations");
        assert_eq!(t_evt["kind"], "thread.created");
        assert!(t_evt["data"]["after"].get("title").is_none());
        let wire = t_evt.to_string();
        assert!(!wire.contains("Getting started"));
        assert!(!wire.contains("secret") && !wire.contains(&expected_hash));
    }

    // open_user returns the founder profile without leaking key or hash.
    let opened = action(a, "open_user", Some("secret"), json!({})).await;
    assert_eq!(opened.0, 200);
    assert_eq!(opened.1["data"]["user"]["id"], user_id);
    assert_eq!(opened.1["data"]["user"]["role"], "founder");
    assert_eq!(opened.1["data"]["user"]["hasKey"], true);
    assert_eq!(opened.1["data"]["inbox"], json!([]));
    let opened_raw = opened.1.to_string();
    assert!(!opened_raw.contains("secret") && !opened_raw.contains(&expected_hash));

    // Conversation privacy: founder opens/lists it; non-member AI agent cannot read or list it.
    let founder_thread = action(a, "open_thread", Some("secret"), json!({"id": thread_id})).await;
    assert_eq!(founder_thread.0, 200);
    assert_eq!(
        founder_thread.1["data"]["thread"]["title"],
        "Getting started"
    );
    assert_eq!(founder_thread.1["data"]["messages"], json!([]));

    let outsider_open = action(
        a,
        "open_thread",
        Some("agent-secret"),
        json!({"id": thread_id}),
    )
    .await;
    assert_eq!(
        (
            outsider_open.0,
            outsider_open.1["problems"][0]["code"].as_str()
        ),
        (422, Some("not_found"))
    );
    let outsider_list = action(a, "search_threads", Some("agent-secret"), json!({})).await;
    assert_eq!(
        (outsider_list.0, outsider_list.1["data"].clone()),
        (200, json!([]))
    );
    let outsider_window = raw_path(
        a,
        "POST",
        "/api/reads/read_thread_window",
        &[
            ("Content-Type", "application/json"),
            ("X-API-Key", "agent-secret"),
        ],
        &json!({"id": thread_id}).to_string(),
    )
    .await;
    assert_eq!(
        (
            outsider_window.0,
            outsider_window.1["problems"][0]["code"].as_str()
        ),
        (422, Some("not_found"))
    );
    let outsider_find = raw_path(
        a,
        "GET",
        "/api/search?q=Getting",
        &[("X-API-Key", "agent-secret")],
        "",
    )
    .await;
    assert_eq!(
        (outsider_find.0, outsider_find.1["conversations"].clone()),
        (200, json!([]))
    );

    // Repeat start after binding: invalid body still 400 (matching TS order), valid body 409,
    // wrong key still 401 (never reveals started state).
    assert_eq!(post(a, Some("secret"), "{}").await.0, 400);
    assert_eq!(
        post(a, Some("secret"), body_a).await,
        (
            409,
            json!({"error":"HyperIdle has already started here.","code":"CONFLICT"})
        )
    );
    assert_eq!(post(a, Some("wrong"), body_a).await.0, 401);

    server.abort();
    second.abort();
}

async fn exercise_boundaries(url: &str, schema: &str) {
    let (db, a, server) = serve(url, schema).await;

    // 80 emojis padded with JS whitespace (BOM/NBSP) and U+0085 (NEL, not JS whitespace) are valid.
    let emoji_80 = "😀".repeat(80);
    let body = json!({
        "name": format!(" \u{a0}\u{feff}{emoji_80}\t "),
        "company": "\u{85}",
    })
    .to_string();
    let (st, ok) = raw_path(a, "POST", "/api/start", &[("X-API-Key", "secret")], &body).await;
    assert_eq!(st, 200, "{ok}");
    let row = db
        .read()
        .await
        .query_one(
            "SELECT u.name, u.role, g.name FROM users u JOIN user_teams ut ON ut.user_id=u.id JOIN teams g ON g.id=ut.team_id WHERE u.kind='human'",
            &[],
        )
        .await
        .unwrap();
    assert_eq!(row.get::<_, &str>(0), emoji_80);
    assert_eq!(row.get::<_, &str>(1), "founder");
    assert_eq!(row.get::<_, &str>(2), "\u{85}");

    // Clear key_hash on the existing human: deployment key is unbound again,
    // yet /api/start still returns 409 and never binds the deployment key to the existing human.
    db.read()
        .await
        .execute("UPDATE users SET key_hash=NULL WHERE kind='human'", &[])
        .await
        .unwrap();
    let (st, conflict) = raw_path(
        a,
        "POST",
        "/api/start",
        &[("X-API-Key", "secret")],
        r#"{"name":"Second","company":"Other"}"#,
    )
    .await;
    assert_eq!(
        (st, conflict),
        (
            409,
            json!({"error":"HyperIdle has already started here.","code":"CONFLICT"})
        )
    );
    assert_eq!(
        raw_path(a, "GET", "/api/health/auth", &[("X-API-Key", "secret")], "")
            .await
            .1["userId"],
        ""
    );

    server.abort();
}
