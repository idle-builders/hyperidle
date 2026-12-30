use hyperidle_domain::dates::{DAY, parse_rfc3339, unix_nanos};
use hyperidle_http::{Client, ClientRequest};
use hyperidle_parity::{BUILDER_KEY, FINN_KEY, MAYA_KEY, load, world, write_files};
use hyperidle_storage::{Store, migrate};
use serde_json::{Value, json};
use std::{collections::BTreeSet, path::Path, time::SystemTime};

/// A fresh migrated database, its connection settings and a connection.
fn fresh(
    url: &str,
    name: &str,
    store: Store,
    folder: &str,
) -> (
    hyperidle_pg::blocking::Config,
    hyperidle_pg::blocking::Client,
) {
    let mut admin = hyperidle_pg::blocking::Client::connect(url).unwrap();
    let drop = format!("DROP DATABASE IF EXISTS {name} WITH (FORCE)");
    admin.batch_execute(&drop).unwrap();
    admin
        .batch_execute(&format!("CREATE DATABASE {name}"))
        .unwrap();
    let mut config: hyperidle_pg::blocking::Config = url.parse().unwrap();
    config.dbname(name);
    let mut client = config.connect().unwrap();
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join(folder);
    migrate(&mut client, store, &folder).unwrap();
    (config, client)
}

fn ids(rows: &Value) -> BTreeSet<String> {
    rows.as_array()
        .unwrap()
        .iter()
        .map(|row| row["id"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn the_real_server_reads_what_the_old_database_holds() {
    let url = std::env::var("HYPERIDLE_TEST_PG").unwrap();
    let root = hyperidle_domain::temp::TempDir::new().unwrap();
    let now = SystemTime::now() + DAY * 40;
    let world = world(now, root.path()).unwrap();
    write_files(&world, root.path()).unwrap();
    let (_, mut runner) = fresh(
        &url,
        "parity_runner",
        Store::Runner,
        "../../framework/runner-db/drizzle",
    );
    load(&mut runner, &world, "runner").unwrap();
    let (config, mut client) = fresh(
        &url,
        "parity_workspace",
        Store::LocalWorkspace,
        "../../framework/db/drizzle",
    );
    // Loading twice leaves one copy and resets sequences.
    load(&mut client, &world, "workspace").unwrap();
    let before_reload: i64 = client
        .query_one(
            "INSERT INTO pending_workflow_events (change_id, step_id)
             VALUES ('demo-ch-task-trials', 'demo-wf-growth-weekly-themes')
             RETURNING sequence",
            &[],
        )
        .unwrap()
        .get(0);
    assert_eq!(before_reload, 1);

    load(&mut client, &world, "workspace").unwrap();
    let after_reload: i64 = client
        .query_one(
            "INSERT INTO pending_workflow_events (change_id, step_id)
             VALUES ('demo-ch-task-trials', 'demo-wf-growth-weekly-themes')
             RETURNING sequence",
            &[],
        )
        .unwrap()
        .get(0);
    assert_eq!(after_reload, 1);

    // Reload clean world for server checks.
    load(&mut client, &world, "workspace").unwrap();
    load(&mut runner, &world, "runner").unwrap();
    for (database, client) in [("workspace", &mut client), ("runner", &mut runner)] {
        for (table, rows) in world[database].as_object().unwrap() {
            let count: i64 = client
                .query_one(&format!("SELECT count(*) FROM \"{table}\""), &[])
                .unwrap()
                .get(0);
            assert_eq!(count as usize, rows.as_array().unwrap().len(), "{table}");
        }
    }
    // The global team was made 100 days before the moment given.
    let made: String = client
        .query_one("SELECT created_at FROM teams WHERE is_global", &[])
        .unwrap()
        .get(0);
    let (made, _) = parse_rfc3339(&made).unwrap();
    let off = unix_nanos(now - DAY * 100) - unix_nanos(made);
    assert!(off.abs() < 1_000_000_000);
    assert!(
        root.path()
            .join("spaces/Builder/northwind/README.md")
            .is_file()
    );

    tokio::runtime::Runtime::new().unwrap().block_on(read(
        &url,
        config.get_dbname().unwrap(),
        &world,
    ));
}

async fn read(url: &str, name: &str, world: &Value) {
    let (db, connection) = url
        .parse::<hyperidle_pg::Config>()
        .unwrap()
        .dbname(name)
        .connect()
        .await
        .unwrap();
    tokio::spawn(connection);
    let db = std::sync::Arc::new(tokio::sync::RwLock::new(db));
    let app =
        hyperidle_server::router(hyperidle_server::Inbox::new(db), "deployment", "1").unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { hyperidle_server::serve(listener, app).await });
    let client = Client::default();
    let call = async |action: &str, key: &str, input: Value| {
        let request = ClientRequest::post(format!("http://{address}/api/actions/{action}"))
            .header("X-API-Key", key)
            .json(input);
        let response = client.send(&request).await.unwrap();
        let status = response.status();
        let body = response.bytes(usize::MAX).await.unwrap();
        let body: Value = serde_json::from_slice(&body).unwrap();
        assert!((200..300).contains(&status), "{action}: {body}");
        body["data"].clone()
    };

    let rows = |table: &str| world["workspace"][table].clone();
    // An agent's own notes show only to it and its owner: Maya's agent and the
    // plugin's agent keep theirs from Finn (27 documents, matching the old server).
    let owned: BTreeSet<_> = rows("users")
        .as_array()
        .unwrap()
        .iter()
        .filter(|u| u["id"] == "demo-founder" || u["owner_user_id"] == "demo-founder")
        .map(|u| u["id"].clone().to_string())
        .collect();
    let documents: Value = rows("documents")
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| {
            d["scope_kind"] != "user"
                || d["slot"] != "ordinary"
                || d["parent_kind"] == "task"
                || d["parent_kind"] == "thread"
                || owned.contains(&d["scope_id"].to_string())
        })
        .cloned()
        .collect();
    for (action, table, expected) in [
        ("search_threads", "threads", rows("threads")),
        ("search_tasks", "tasks", rows("tasks")),
        ("search_documents", "documents", documents),
        ("search_workflows", "workflows", rows("workflows")),
        ("search_users", "users", rows("users")),
    ] {
        let found = call(action, FINN_KEY, json!({"ids": ids(&rows(table))})).await;
        assert_eq!(ids(&found), ids(&expected), "{table}");
        println!(
            "{table}: {} of {}",
            ids(&found).len(),
            ids(&rows(table)).len()
        );
    }
    let users = call("search_users", FINN_KEY, json!({})).await;
    assert_eq!(users.as_array().unwrap().len(), 6);
    let teams: BTreeSet<_> = users
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|u| ids(&u["teams"]))
        .collect();
    assert_eq!(teams, ids(&rows("teams")));
    for key in [MAYA_KEY, BUILDER_KEY] {
        call("search_users", key, json!({})).await;
    }
    parse_rfc3339(users[0]["createdAt"].as_str().unwrap()).unwrap();
}
