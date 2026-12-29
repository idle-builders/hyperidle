use crate::support;
use serde_json::{Value, json};
use tokio::net::TcpListener;

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn a_repeated_write_happens_once() {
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
        "INSERT INTO users(id,name,kind,role,status,created_at,key_hash) VALUES
           ('me','Me','human','member','active','2025',encode(sha256('secret'),'hex')),
           ('other','Other','human','member','active','2025',encode(sha256('other-secret'),'hex')),
           ('system:propagation','HyperIdle','ai','system','active','2025',NULL);
         INSERT INTO teams(id,name,created_at,is_global) VALUES ('t','Team','2025',false);
         INSERT INTO user_teams(user_id,team_id) VALUES ('me','t'),('other','t');",
    )
    .await
    .unwrap();
    let db = std::sync::Arc::new(tokio::sync::RwLock::new(db));
    let app = hyperidle_server::router(hyperidle_server::Inbox::new(db.clone()), "deployment", "1")
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let write = async |who: &str, name: &str, key: &str, input: &Value| {
        support::raw_path(
            addr,
            "POST",
            &format!("/api/actions/{name}"),
            &[
                ("Content-Type", "application/json"),
                ("X-API-Key", who),
                ("X-HyperIdle-Write", key),
            ],
            &input.to_string(),
        )
        .await
    };
    let count = async |table: &str| {
        db.read()
            .await
            .query_one(&format!("SELECT count(*) FROM {table}"), &[])
            .await
            .unwrap()
            .get::<_, i64>(0)
    };
    let key = |n: u32| format!("00000000-0000-4000-8000-{n:012}");

    let step = json!({"who":{"type":"person","userId":"other"},"schedule":"0 8 * * *"});
    for (n, (name, table, input)) in [
        ("edit_task", "tasks", json!({"title":"Plan","teamId":"t"})),
        (
            "edit_document",
            "documents",
            json!({"title":"Notes","body":"Text"}),
        ),
        (
            "edit_workflow",
            "workflows",
            json!({"add":[{"teamId":"t","name":"Daily","steps":[step]}]}),
        ),
        (
            "adjust_thread",
            "threads",
            json!({"host":{"kind":"team","id":"t"},"title":"Talk"}),
        ),
        (
            "edit_user",
            "users",
            json!({"name":"Bot","kind":"ai","teams":["Team"]}),
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let key = key(n as u32);
        let before = count(table).await;
        let first = write("secret", name, &key, &input).await;
        assert_eq!(first.0, 200, "{name}: {first:?}");
        let after = count(table).await;
        assert_eq!(after, before + 1, "{name}");
        let changes = count("changes").await;
        assert_eq!(
            write("secret", name, &key, &input).await,
            first,
            "{name} answers the same"
        );
        assert_eq!(count(table).await, after, "{name} wrote twice");
        assert_eq!(count("changes").await, changes);
    }

    // The same key never hides a different change, and belongs to one person.
    let (status, reply) = write("secret", "edit_task", &key(0), &json!({"title":"Other"})).await;
    assert_eq!(status, 422, "{reply}");
    assert_eq!(reply["problems"][0]["code"], "write_key_reused");
    let tasks = count("tasks").await;
    let plan = json!({"title":"Plan","teamId":"t"});
    assert_eq!(
        write("other-secret", "edit_task", &key(0), &plan).await.0,
        200
    );
    assert_eq!(count("tasks").await, tasks + 1);

    // A refused change leaves nothing behind, so it can be tried again.
    let bad = json!({"title":"Child","teamId":"t","parentTaskId":"absent"});
    for _ in 0..2 {
        assert_eq!(write("secret", "edit_task", &key(20), &bad).await.0, 422);
    }
    assert_eq!(write("secret", "edit_task", &key(20), &plan).await.0, 200);
    assert_eq!(write("secret", "edit_task", "short", &plan).await.0, 422);

    // Without a key, the same words twice are two tasks.
    let tasks = count("tasks").await;
    for _ in 0..2 {
        let sent = support::action(addr, "edit_task", Some("secret"), plan.clone()).await;
        assert_eq!(sent.0, 200);
    }
    assert_eq!(count("tasks").await, tasks + 2);

    // A runner's new secret is never stored.
    let kept = count("write_receipts").await;
    let bot: String = db
        .read()
        .await
        .query_one("SELECT id FROM users WHERE name='Bot'", &[])
        .await
        .unwrap()
        .get(0);
    let minted = write(
        "secret",
        "edit_user",
        &key(30),
        &json!({"id":bot,"key":"new"}),
    )
    .await;
    assert_eq!(minted.0, 200, "{minted:?}");
    assert_eq!(count("write_receipts").await, kept);

    // Receipts last a day.
    db.read()
        .await
        .batch_execute("UPDATE write_receipts SET at=now()-interval '25 hours'")
        .await
        .unwrap();
    let tasks = count("tasks").await;
    assert_eq!(write("secret", "edit_task", &key(0), &plan).await.0, 200);
    assert_eq!(count("tasks").await, tasks + 1, "an old answer is not used");
    assert_eq!(count("write_receipts").await, 1);

    // Two keys on one request are a mistake.
    let body = plan.to_string();
    let (a, b) = (key(41), key(42));
    let headers = [
        ("Content-Type", "application/json"),
        ("X-API-Key", "secret"),
        ("X-HyperIdle-Write", a.as_str()),
        ("X-HyperIdle-Write", b.as_str()),
    ];
    let twice = support::raw_path(addr, "POST", "/api/actions/edit_task", &headers, &body).await;
    assert_eq!(twice.0, 422, "{twice:?}");
    server.abort();
}
