use crate::support;
use serde_json::{Value, json};
use std::{
    fs,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio::net::TcpListener;
use tokio_postgres::{Client, NoTls};

const SCHEMA: &str = "https://agent-plugins.org/schemas/1.0.0/plugin.schema.json";

async fn connect(url: &str, schema: &str) -> Client {
    let (db, conn) = url
        .parse::<tokio_postgres::Config>()
        .unwrap()
        .dbname(schema)
        .connect(NoTls)
        .await
        .unwrap();
    tokio::spawn(conn);
    db
}

async fn seed(db: &Client) {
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
         INSERT INTO users(id,name,kind,role,status,created_at,key_hash) VALUES
           ('agent','Writer','ai','agent','active','2025',encode(sha256('runner-secret'),'hex'));",
    )
    .await
    .unwrap();
}

async fn spawn_server(
    db: Arc<tokio::sync::RwLock<Client>>,
    storage_dir: &Path,
    shared: bool,
) -> (SocketAddr, tokio::task::JoinHandle<()>) {
    let inbox = hyperidle_server::Inbox::new(db);
    let app = hyperidle_server::router(inbox, "deployment", "1")
        .unwrap()
        .layer(axum::Extension(hyperidle_server::BundledPlugins(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins"),
        )))
        .layer(axum::Extension(hyperidle_server::PluginStorage {
            base: Some(storage_dir.to_owned()),
            shared,
        }));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (addr, server)
}

fn write_file(root: &Path, rel: &str, body: &str) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, body).unwrap();
}

fn write_plugin(
    root: &Path,
    manifest: Value,
    skills: &[(&str, &str)],
    mcp: Option<Value>,
) -> PathBuf {
    if root.exists() {
        fs::remove_dir_all(root).unwrap();
    }
    fs::create_dir_all(root).unwrap();
    write_file(root, "plugin.json", &manifest.to_string());
    for (dir, body) in skills {
        write_file(root, &format!("skills/{dir}/SKILL.md"), body);
    }
    if let Some(mcp) = mcp {
        write_file(root, "mcp.json", &mcp.to_string());
    }
    root.to_owned()
}

/// Everything in the storage folder.
fn install_dirs(storage: &Path) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(storage)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

fn contribution<'a>(view: &'a Value, kind: &str, predicate: impl Fn(&Value) -> bool) -> &'a Value {
    view["contributions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["kind"] == kind && predicate(c))
        .unwrap_or_else(|| panic!("missing {kind} contribution in {view}"))
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn install() {
    support::migrated(exercise_basic);
}

async fn exercise_basic(url: &str, schema: &str) {
    let db = connect(url, schema).await;
    seed(&db).await;
    let db = Arc::new(tokio::sync::RwLock::new(db));
    let tmp = hyperidle_domain::temp::TempDir::new().unwrap();
    let (addr, server) = spawn_server(db.clone(), tmp.path(), false).await;
    let edit =
        async |input: Value| support::action(addr, "edit_plugin", Some("secret"), input).await;

    assert_eq!(edit(json!({})).await.1["problems"][0]["code"], "one_change");
    assert_eq!(edit(json!({"id":"none","remove":false})).await.0, 400);
    assert_eq!(
        edit(json!({"id":"never-installed","state":"enabled"}))
            .await
            .1["problems"][0]["code"],
        "unknown_plugin"
    );
    assert_eq!(
        edit(json!({"source":{"kind":"bundled","name":"document-management","scope":{"kind":"team","teamId":"missing-team"}}})).await.1["problems"][0]["code"],
        "unknown_team"
    );

    let source = json!({"source":{"kind":"bundled","name":"document-management","scope":{"kind":"team","teamId":"t"}}});
    let installed = edit(source.clone()).await;
    assert_eq!(installed.0, 200, "{installed:?}");
    let id = "document-management@t";
    assert_eq!(installed.1["data"]["id"], id);
    let parts = installed.1["data"]["contributions"].as_array().unwrap();
    let key = &parts.iter().find(|p| p["slot"] == "skill").unwrap()["key"];
    let change = support::action(
        addr,
        "edit_document",
        Some("secret"),
        json!({"id":key,"body":"My skill"}),
    )
    .await;
    assert_eq!(change.0, 200, "{change:?}");
    assert_eq!(edit(source).await.0, 200);
    let body = async || {
        db.read()
            .await
            .query_one(
                "SELECT body FROM documents WHERE id=$1",
                &[&key.as_str().unwrap()],
            )
            .await
            .unwrap()
            .get::<_, String>(0)
    };
    assert_eq!(body().await, "My skill");
    assert_eq!(
        edit(json!({"id":id,"restore":{"contribution":key}}))
            .await
            .0,
        200
    );
    assert_ne!(body().await, "My skill");
    assert_eq!(
        edit(json!({"id":id,"state":"disabled"})).await.1["data"]["state"],
        "disabled"
    );
    assert_eq!(
        edit(json!({"id":id,"remove":true})).await.1["data"]["state"],
        "disabled"
    );
    assert_eq!(
        edit(json!({"id":id,"remove":true})).await.1["problems"][0]["code"],
        "plugin_removed"
    );
    assert_eq!(
        edit(json!({"id":id,"state":"enabled"})).await.1["data"]["state"],
        "enabled"
    );
    server.abort();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn bundled_skills_come_back_the_same_after_removal() {
    support::migrated(async |url, schema| {
        let db = connect(url, schema).await;
        seed(&db).await;
        // A plugin of the team that was removed stands in no one's way.
        db.batch_execute(
            "INSERT INTO plugins(id,name,version,state,installed_at,updated_at,removed_at,scope_team_id,source_kind,source_address)
             VALUES('role-personas@t','role-personas','1.0.0','removed','2025','2025','2025','t','bundled','role-personas')",
        )
        .await
        .unwrap();
        let db = Arc::new(tokio::sync::RwLock::new(db));
        let tmp = hyperidle_domain::temp::TempDir::new().unwrap();
        let (addr, server) = spawn_server(db.clone(), tmp.path(), false).await;
        let edit =
            async |input: Value| support::action(addr, "edit_plugin", Some("secret"), input).await;
        let source = json!({"source":{"kind":"bundled","name":"discipline-skills","scope":{"kind":"team","teamId":"t"}}});
        let installed = edit(source.clone()).await.1["data"].clone();
        assert_eq!(installed["id"], "discipline-skills@t");
        assert_eq!(installed["scope"], json!({"kind":"team","teamId":"t"}));
        let parts = installed["contributions"].clone();
        let mut skills: Vec<_> = parts
            .as_array()
            .unwrap()
            .iter()
            .map(|p| {
                assert_eq!(
                    (&p["kind"], &p["slot"]),
                    (&json!("document"), &json!("skill"))
                );
                p["label"].as_str().unwrap()
            })
            .collect();
        skills.sort();
        assert_eq!(
            skills,
            [
                "builder",
                "designer",
                "facilitator",
                "growth",
                "ops",
                "product-manager",
                "qa-engineer"
            ]
        );
        assert_eq!(
            edit(json!({"id":"discipline-skills@t","remove":true}))
                .await
                .0,
            200
        );
        let again = edit(source).await.1["data"].clone();
        assert_eq!(again["state"], "enabled");
        assert_eq!(again["contributions"], parts);
        let agents: i64 = db
            .read()
            .await
            .query_one(
                "SELECT count(*) FROM users WHERE kind='ai' AND role<>'system'",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(agents, 1, "only the one that was there");
        server.abort();
    });
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn reinstall_preserves_edits_and_retires_stale() {
    support::migrated(exercise_reinstall);
}

async fn exercise_reinstall(url: &str, schema: &str) {
    let db = connect(url, schema).await;
    seed(&db).await;
    let db = Arc::new(tokio::sync::RwLock::new(db));
    let storage = hyperidle_domain::temp::TempDir::new().unwrap();
    let src = hyperidle_domain::temp::TempDir::new().unwrap();
    let plugin_dir = src.path().join("pkg");

    let v1 = json!({
        "$schema": SCHEMA,
        "name": "suite",
        "version": "1.0.0",
        "description": "v1",
        "extensions": {
            "io.hyperidle": {
                "agents": [
                    {"id": "keep-agent", "name": "Keeper", "discipline": "builder", "agentCategory": "team", "what": "Builds things"},
                    {"id": "drop-agent", "name": "Dropper", "discipline": "qa", "agentCategory": "team", "what": "Drops later"}
                ],
                "workflows": [
                    {"id": "edited-wf", "name": "Edited WF", "agentId": "keep-agent", "schedule": "0 3 * * 0", "prompt": "Original edited prompt"},
                    {"id": "updated-wf", "name": "Updated WF", "agentId": "keep-agent", "event": "task.changed", "filter": {"state": "done"}, "prompt": "Updated wf prompt"},
                    {"id": "drop-wf", "name": "Drop WF", "agentId": "drop-agent", "schedule": "0 5 * * 0", "prompt": "Drop prompt"}
                ]
            }
        }
    });
    write_plugin(
        &plugin_dir,
        v1,
        &[
            ("keep-skill", "Original skill body"),
            ("scope-skill", "Scope skill body"),
            ("drop-skill", "Drop skill body"),
        ],
        Some(json!({"tracker": {"url": "https://example.invalid/mcp"}})),
    );

    let (addr, server) = spawn_server(db.clone(), storage.path(), false).await;
    let edit =
        async |input: Value| support::action(addr, "edit_plugin", Some("secret"), input).await;
    let source = json!({
        "source": {
            "kind": "folder",
            "path": plugin_dir.to_str().unwrap(),
            "scope": {"kind": "team", "teamId": "t"}
        }
    });

    let installed = edit(source.clone()).await;
    assert_eq!(installed.0, 200, "{installed:?}");
    let data = &installed.1["data"];
    assert_eq!(data["id"], "suite@t");
    assert_eq!(data["source"]["found"], true);
    assert_eq!(
        contribution(data, "mcp_server", |_| true)["key"],
        "suite/tracker"
    );

    let keep_agent = contribution(data, "agent", |c| c["label"] == "Keeper")["key"]
        .as_str()
        .unwrap()
        .to_owned();
    let drop_agent = contribution(data, "agent", |c| c["label"] == "Dropper")["key"]
        .as_str()
        .unwrap()
        .to_owned();
    let edited_wf = contribution(data, "workflow", |c| c["label"] == "Edited WF")["key"]
        .as_str()
        .unwrap()
        .to_owned();
    let updated_wf = contribution(data, "workflow", |c| c["label"] == "Updated WF")["key"]
        .as_str()
        .unwrap()
        .to_owned();
    let drop_wf = contribution(data, "workflow", |c| c["label"] == "Drop WF")["key"]
        .as_str()
        .unwrap()
        .to_owned();
    let keep_skill = contribution(data, "document", |c| c["label"] == "keep-skill")["key"]
        .as_str()
        .unwrap()
        .to_owned();
    let scope_skill = contribution(data, "document", |c| c["label"] == "scope-skill")["key"]
        .as_str()
        .unwrap()
        .to_owned();
    let drop_skill = contribution(data, "document", |c| c["label"] == "drop-skill")["key"]
        .as_str()
        .unwrap()
        .to_owned();
    let edited_prompt = contribution(data, "document", |c| c["label"] == "Edited WF")["key"]
        .as_str()
        .unwrap()
        .to_owned();
    let drop_prompt = contribution(data, "document", |c| c["label"] == "Drop WF")["key"]
        .as_str()
        .unwrap()
        .to_owned();

    let first_snapshots = install_dirs(storage.path());
    assert_eq!(first_snapshots.len(), 1);

    // Edit agent, skill, prompt, and workflow (including pausing it) so they become detached.
    let res = support::action(
        addr,
        "edit_user",
        Some("secret"),
        json!({"id": keep_agent, "name": "Custom Keeper", "discipline": "ops", "what": "Custom bio"}),
    )
    .await;
    assert_eq!(res.0, 200, "{res:?}");

    let res = support::action(
        addr,
        "edit_document",
        Some("secret"),
        json!({"id": keep_skill, "body": "Custom skill body"}),
    )
    .await;
    assert_eq!(res.0, 200, "{res:?}");

    let res = support::action(
        addr,
        "edit_document",
        Some("secret"),
        json!({"id": edited_prompt, "body": "Custom prompt body"}),
    )
    .await;
    assert_eq!(res.0, 200, "{res:?}");

    let res = support::action(
        addr,
        "edit_workflow",
        Some("secret"),
        json!({
            "change": [{
                "id": edited_wf,
                "paused": true,
                "steps": [{
                    "id": edited_wf,
                    "who": {"type": "agent", "agentId": keep_agent},
                    "schedule": "0 9 * * 1"
                }]
            }]
        }),
    )
    .await;
    assert_eq!(res.0, 200, "{res:?}");

    // Change scope of scope_skill to factory, then archive it (archived + scope changed).
    let res = support::action(
        addr,
        "edit_document",
        Some("secret"),
        json!({"id": scope_skill, "scopeKind": "factory", "scopeId": null}),
    )
    .await;
    assert_eq!(res.0, 200, "{res:?}");
    let res = support::action(
        addr,
        "edit_document",
        Some("secret"),
        json!({"id": scope_skill, "status": "archived"}),
    )
    .await;
    assert_eq!(res.0, 200, "{res:?}");

    // Simulate a legacy/cascaded plugin_contributions.id mismatch on a kept contribution.
    db.read()
        .await
        .execute(
            "UPDATE plugin_contributions SET id='legacy_pc_keep_agent' WHERE plugin_id='suite@t' AND kind='agent' AND entity_id=$1",
            &[&keep_agent],
        )
        .await
        .unwrap();

    // Write v2: change updated-wf trigger, change edited-wf & keep-skill content, drop drop-* contributions.
    let v2 = json!({
        "$schema": SCHEMA,
        "name": "suite",
        "version": "2.0.0",
        "description": "v2",
        "extensions": {
            "io.hyperidle": {
                "agents": [
                    {"id": "keep-agent", "name": "Keeper v2", "discipline": "design", "agentCategory": "team", "what": "Builds v2"}
                ],
                "workflows": [
                    {"id": "edited-wf", "name": "Edited WF v2", "agentId": "keep-agent", "schedule": "0 6 * * 2", "prompt": "v2 edited prompt"},
                    {"id": "updated-wf", "name": "Updated WF", "agentId": "keep-agent", "schedule": "30 4 * * 3", "prompt": "Updated wf prompt"}
                ]
            }
        }
    });
    write_plugin(
        &plugin_dir,
        v2,
        &[
            ("keep-skill", "v2 skill body"),
            ("scope-skill", "Scope skill body"),
        ],
        None,
    );

    let reinstalled = edit(source).await;
    assert_eq!(reinstalled.0, 200, "{reinstalled:?}");
    let data = &reinstalled.1["data"];
    assert_eq!(data["version"], "2.0.0");

    // The install keeps its one folder.
    let second_snapshots = install_dirs(storage.path());
    assert_eq!(second_snapshots.len(), 1);
    assert_eq!(second_snapshots, first_snapshots);

    let conn = db.read().await;

    // Kept agent (including legacy contribution id) stayed active, kept edits, stayed tracked & detached.
    let agent_row = conn
        .query_one(
            "SELECT name,discipline,what,status FROM users WHERE id=$1",
            &[&keep_agent],
        )
        .await
        .unwrap();
    assert_eq!(agent_row.get::<_, &str>(0), "Custom Keeper");
    assert_eq!(agent_row.get::<_, &str>(1), "ops");
    assert_eq!(agent_row.get::<_, Option<&str>>(2), Some("Custom bio"));
    assert_eq!(agent_row.get::<_, &str>(3), "active");
    let agent_contrib = conn
        .query_one(
            "SELECT detached_at,detached_by FROM plugin_contributions WHERE plugin_id='suite@t' AND kind='agent' AND entity_id=$1",
            &[&keep_agent],
        )
        .await
        .unwrap();
    assert!(agent_contrib.get::<_, Option<&str>>(0).is_some());
    assert_eq!(agent_contrib.get::<_, Option<&str>>(1), Some("me"));

    // Edited workflow preserved BOTH its edited schedule AND paused=true!
    let wf_row = conn
        .query_one(
            "SELECT w.paused,s.schedule,s.event FROM workflows w JOIN workflow_steps s ON s.workflow_id=w.id WHERE w.id=$1",
            &[&edited_wf],
        )
        .await
        .unwrap();
    assert!(
        wf_row.get::<_, bool>(0),
        "detached workflow must stay paused on reinstall"
    );
    assert_eq!(wf_row.get::<_, Option<&str>>(1), Some("0 9 * * 1"));
    assert_eq!(wf_row.get::<_, Option<&str>>(2), None);

    // Unedited workflow took v2's new schedule, cleared event/filter, computed next_run_at, and is active.
    let upd_row = conn
        .query_one(
            "SELECT w.paused,s.schedule,s.event,s.filter,s.next_run_at FROM workflows w JOIN workflow_steps s ON s.workflow_id=w.id WHERE w.id=$1",
            &[&updated_wf],
        )
        .await
        .unwrap();
    assert!(!upd_row.get::<_, bool>(0));
    assert_eq!(upd_row.get::<_, Option<&str>>(1), Some("30 4 * * 3"));
    assert_eq!(upd_row.get::<_, Option<&str>>(2), None);
    assert_eq!(upd_row.get::<_, Option<&str>>(3), None);
    assert!(upd_row.get::<_, Option<&str>>(4).is_some());

    // Edited skill and prompt preserved bodies and detached_at.
    for (doc_id, expected_body) in [
        (&keep_skill, "Custom skill body"),
        (&edited_prompt, "Custom prompt body"),
    ] {
        let doc = conn
            .query_one("SELECT body,status FROM documents WHERE id=$1", &[doc_id])
            .await
            .unwrap();
        assert_eq!(doc.get::<_, &str>(0), expected_body);
        assert_eq!(doc.get::<_, &str>(1), "active");
        let detached: Option<String> = conn
            .query_one(
                "SELECT detached_at FROM plugin_contributions WHERE plugin_id='suite@t' AND entity_id=$1",
                &[doc_id],
            )
            .await
            .unwrap()
            .get(0);
        assert!(detached.is_some());
    }

    // Archived document with changed scope was reopened AND its scope restored to team/t.
    let scope_doc = conn
        .query_one(
            "SELECT status,scope_kind,scope_id,body FROM documents WHERE id=$1",
            &[&scope_skill],
        )
        .await
        .unwrap();
    assert_eq!(scope_doc.get::<_, &str>(0), "active");
    assert_eq!(scope_doc.get::<_, &str>(1), "team");
    assert_eq!(scope_doc.get::<_, Option<&str>>(2), Some("t"));
    assert_eq!(scope_doc.get::<_, &str>(3), "Scope skill body");

    // Stale contributions retired: agent inactive, workflow deleted, documents archived, registry cleaned.
    assert_eq!(
        conn.query_one("SELECT status FROM users WHERE id=$1", &[&drop_agent])
            .await
            .unwrap()
            .get::<_, &str>(0),
        "inactive"
    );
    assert!(
        conn.query_opt("SELECT 1 FROM workflows WHERE id=$1", &[&drop_wf])
            .await
            .unwrap()
            .is_none()
    );
    for stale_doc in [&drop_skill, &drop_prompt] {
        assert_eq!(
            conn.query_one("SELECT status FROM documents WHERE id=$1", &[stale_doc])
                .await
                .unwrap()
                .get::<_, &str>(0),
            "archived"
        );
    }
    for stale in [&drop_agent, &drop_wf, &drop_skill, &drop_prompt] {
        assert!(
            conn.query_opt(
                "SELECT 1 FROM plugin_contributions WHERE plugin_id='suite@t' AND entity_id=$1",
                &[stale],
            )
            .await
            .unwrap()
            .is_none()
        );
    }

    drop(conn);

    // Disable, delete updated_wf via edit_workflow, then reinstall v2:
    // - plugin comes back enabled (disabled_at cleared)
    // - deleted workflow is recreated live
    // - detached edited_wf stays paused
    assert_eq!(
        edit(json!({"id": "suite@t", "state": "disabled"})).await.0,
        200
    );
    assert_eq!(
        support::action(
            addr,
            "edit_workflow",
            Some("secret"),
            json!({"remove": [updated_wf]}),
        )
        .await
        .0,
        200
    );
    let rev2 = edit(json!({
        "source": {
            "kind": "folder",
            "path": plugin_dir.to_str().unwrap(),
            "scope": {"kind": "team", "teamId": "t"}
        }
    }))
    .await;
    assert_eq!(rev2.0, 200, "{rev2:?}");
    assert_eq!(rev2.1["data"]["state"], "enabled");
    assert!(rev2.1["data"]["disabledAt"].is_null());
    {
        let conn = db.read().await;
        assert!(
            !conn
                .query_one("SELECT paused FROM workflows WHERE id=$1", &[&updated_wf])
                .await
                .unwrap()
                .get::<_, bool>(0),
            "deleted workflow must be recreated live on reinstall"
        );
        assert!(
            conn.query_one("SELECT paused FROM workflows WHERE id=$1", &[&edited_wf])
                .await
                .unwrap()
                .get::<_, bool>(0),
            "detached workflow must remain paused across disable + reinstall"
        );
    }

    // Reinstall v3 with zero contributions: retires every remaining agent/workflow/document cleanly.
    write_plugin(
        &plugin_dir,
        json!({
            "$schema": SCHEMA,
            "name": "suite",
            "version": "3.0.0",
            "extensions": {"io.hyperidle": {}}
        }),
        &[],
        None,
    );
    let v3 = edit(json!({
        "source": {
            "kind": "folder",
            "path": plugin_dir.to_str().unwrap(),
            "scope": {"kind": "team", "teamId": "t"}
        }
    }))
    .await;
    assert_eq!(v3.0, 200, "{v3:?}");
    assert_eq!(v3.1["data"]["contributions"], json!([]));
    {
        let conn = db.read().await;
        assert_eq!(
            conn.query_one(
                "SELECT count(*) FROM plugin_contributions WHERE plugin_id='suite@t'",
                &[]
            )
            .await
            .unwrap()
            .get::<_, i64>(0),
            0
        );
        assert_eq!(
            conn.query_one("SELECT status FROM users WHERE id=$1", &[&keep_agent])
                .await
                .unwrap()
                .get::<_, &str>(0),
            "inactive"
        );
        assert!(
            conn.query_opt("SELECT 1 FROM workflows WHERE id=$1", &[&edited_wf])
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(
            conn.query_one("SELECT status FROM documents WHERE id=$1", &[&keep_skill])
                .await
                .unwrap()
                .get::<_, &str>(0),
            "archived"
        );
    }

    server.abort();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn restore_all_kinds_and_errors() {
    support::migrated(exercise_restore);
}

async fn exercise_restore(url: &str, schema: &str) {
    let db = connect(url, schema).await;
    seed(&db).await;
    let db = Arc::new(tokio::sync::RwLock::new(db));
    let storage = hyperidle_domain::temp::TempDir::new().unwrap();
    let src = hyperidle_domain::temp::TempDir::new().unwrap();
    let plugin_dir = src.path().join("restorable");

    write_plugin(
        &plugin_dir,
        json!({
            "$schema": SCHEMA,
            "name": "restorable",
            "version": "1.0.0",
            "extensions": {
                "io.hyperidle": {
                    "agents": [
                        {"id": "bot", "name": "Original Bot", "discipline": "builder", "agentCategory": "team","identity":"identity.md"}
                    ],
                    "workflows": [
                        {"id": "wf", "name": "Check Flow", "agentId": "bot", "event": "task.changed", "filter": {"state": "done"}, "prompt": "Original prompt"}
                    ]
                }
            }
        }),
        &[("guide", "Original guide")],
        None,
    );

    write_file(&plugin_dir, "identity.md", "Original identity");
    let (addr, server) = spawn_server(db.clone(), storage.path(), false).await;
    let edit =
        async |input: Value| support::action(addr, "edit_plugin", Some("secret"), input).await;

    let installed = edit(json!({
        "source": {"kind": "folder", "path": plugin_dir.to_str().unwrap(), "scope": {"kind": "team", "teamId": "t"}}
    }))
    .await;
    assert_eq!(installed.0, 200, "{installed:?}");
    let id = "restorable@t";
    let data = &installed.1["data"];
    let agent_id = contribution(data, "agent", |_| true)["key"]
        .as_str()
        .unwrap()
        .to_owned();
    let wf_id = contribution(data, "workflow", |_| true)["key"]
        .as_str()
        .unwrap()
        .to_owned();
    let skill_id = contribution(data, "document", |c| c["slot"] == "skill")["key"]
        .as_str()
        .unwrap()
        .to_owned();
    let prompt_id = contribution(data, "document", |c| c["slot"] == "prompt")["key"]
        .as_str()
        .unwrap()
        .to_owned();

    let identity = &contribution(data, "document", |c| c["slot"] == "agent_file")["key"];
    assert_eq!(identity, &format!("ki_af_{agent_id}"));
    assert_eq!(
        support::action(
            addr,
            "edit_document",
            Some("secret"),
            json!({"id":identity,"body":"Changed identity"})
        )
        .await
        .0,
        200
    );
    assert_eq!(
        edit(json!({"id":id,"restore":{"contribution":identity}}))
            .await
            .0,
        200
    );
    let row = db
        .read()
        .await
        .query_one(
            "SELECT parent_id,scope_id,body FROM documents WHERE id=$1",
            &[&identity.as_str().unwrap()],
        )
        .await
        .unwrap();
    assert_eq!(row.get::<_, &str>(0), agent_id);
    assert_eq!(row.get::<_, &str>(1), agent_id);
    assert_eq!(row.get::<_, &str>(2), "Original identity");
    // Edit all three kinds: agent, workflow (2 steps + schedule + paused), skill + prompt documents.
    assert_eq!(
        support::action(
            addr,
            "edit_user",
            Some("secret"),
            json!({"id": agent_id, "name": "Renamed Bot", "discipline": "qa", "what": "Temporary bio"}),
        )
        .await
        .0,
        200
    );
    assert_eq!(
        support::action(
            addr,
            "edit_workflow",
            Some("secret"),
            json!({
                "change": [{
                    "id": wf_id,
                    "paused": true,
                    "steps": [
                        {"id": wf_id, "who": {"type": "agent", "agentId": agent_id}, "schedule": "0 8 * * *"},
                        {"who": {"type": "person", "userId": "me"}}
                    ]
                }]
            }),
        )
        .await
        .0,
        200
    );
    for (doc_id, body) in [(&skill_id, "Edited guide"), (&prompt_id, "Edited prompt")] {
        assert_eq!(
            support::action(
                addr,
                "edit_document",
                Some("secret"),
                json!({"id": doc_id, "body": body}),
            )
            .await
            .0,
            200
        );
    }

    // Restore agent: restores name, discipline, resets what to NULL, clears detached.
    let res = edit(json!({"id": id, "restore": {"contribution": agent_id}})).await;
    assert_eq!(res.0, 200, "{res:?}");
    let agent_c = contribution(&res.1["data"], "agent", |_| true);
    assert_eq!(agent_c["label"], "Original Bot");
    assert!(agent_c["detachedAt"].is_null());
    assert!(agent_c["detachedBy"].is_null());
    {
        let row = db
            .read()
            .await
            .query_one(
                "SELECT name,discipline,what FROM users WHERE id=$1",
                &[&agent_id],
            )
            .await
            .unwrap();
        assert_eq!(row.get::<_, &str>(0), "Original Bot");
        assert_eq!(row.get::<_, &str>(1), "builder");
        assert_eq!(row.get::<_, Option<&str>>(2), None);
    }

    // Restore skill + prompt documents: restores original bodies, clears detached.
    for (doc_id, expected) in [
        (&skill_id, "Original guide"),
        (&prompt_id, "Original prompt"),
    ] {
        let res = edit(json!({"id": id, "restore": {"contribution": doc_id}})).await;
        assert_eq!(res.0, 200, "{res:?}");
        let doc_c = contribution(&res.1["data"], "document", |c| c["key"] == *doc_id);
        assert!(doc_c["detachedAt"].is_null());
        let body: String = db
            .read()
            .await
            .query_one("SELECT body FROM documents WHERE id=$1", &[doc_id])
            .await
            .unwrap()
            .get(0);
        assert_eq!(body, expected);
    }

    // Restore workflow while plugin is enabled: collapses back to 1 step, original trigger, paused=false.
    let res = edit(json!({"id": id, "restore": {"contribution": wf_id}})).await;
    assert_eq!(res.0, 200, "{res:?}");
    assert!(contribution(&res.1["data"], "workflow", |_| true)["detachedAt"].is_null());
    {
        let conn = db.read().await;
        let step_count: i64 = conn
            .query_one(
                "SELECT count(*) FROM workflow_steps WHERE workflow_id=$1",
                &[&wf_id],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(step_count, 1);
        let row = conn
            .query_one(
                "SELECT w.paused,s.event,s.schedule,s.filter,s.next_run_at FROM workflows w JOIN workflow_steps s ON s.workflow_id=w.id WHERE w.id=$1",
                &[&wf_id],
            )
            .await
            .unwrap();
        assert!(!row.get::<_, bool>(0));
        assert_eq!(row.get::<_, Option<&str>>(1), Some("task.changed"));
        assert_eq!(row.get::<_, Option<&str>>(2), None);
        assert_eq!(row.get::<_, Option<&str>>(3), Some(r#"{"state":"done"}"#));
        assert_eq!(row.get::<_, Option<&str>>(4), None);
    }

    // Disable plugin, edit workflow again, then restore: workflow MUST stay paused=true while disabled;
    // restoring an archived document returns restore_failed.
    assert_eq!(edit(json!({"id": id, "state": "disabled"})).await.0, 200);
    let edit_wf = support::action(
        addr,
        "edit_workflow",
        Some("secret"),
        json!({
            "change": [{
                "id": wf_id,
                "paused": false,
                "steps": [{"id": wf_id, "who": {"type": "person", "userId": "me"}, "schedule": "0 8 * * *"}]
            }]
        }),
    )
    .await;
    assert_eq!(edit_wf.0, 200, "{edit_wf:?}");
    let res = edit(json!({"id": id, "restore": {"contribution": wf_id}})).await;
    assert_eq!(res.0, 200, "{res:?}");
    assert!(
        db.read()
            .await
            .query_one("SELECT paused FROM workflows WHERE id=$1", &[&wf_id])
            .await
            .unwrap()
            .get::<_, bool>(0),
        "restoring a workflow on a disabled plugin must keep it paused"
    );
    let archived_restore = edit(json!({"id": id, "restore": {"contribution": skill_id}})).await;
    assert_eq!(archived_restore.0, 422);
    assert_eq!(archived_restore.1["problems"][0]["code"], "restore_failed");

    // Re-enable, then delete workflow via edit_workflow: restore must fail with source_not_found
    // and MUST NOT silently recreate the deleted workflow.
    assert_eq!(edit(json!({"id": id, "state": "enabled"})).await.0, 200);
    assert_eq!(
        support::action(
            addr,
            "edit_workflow",
            Some("secret"),
            json!({"remove": [wf_id]}),
        )
        .await
        .0,
        200
    );
    let missing_wf = edit(json!({"id": id, "restore": {"contribution": wf_id}})).await;
    assert_eq!(missing_wf.0, 422, "{missing_wf:?}");
    assert_eq!(missing_wf.1["problems"][0]["code"], "source_not_found");
    assert!(
        db.read()
            .await
            .query_opt("SELECT 1 FROM workflows WHERE id=$1", &[&wf_id])
            .await
            .unwrap()
            .is_none()
    );

    // unknown_contribution
    let unknown = edit(json!({"id": id, "restore": {"contribution": "not-owned"}})).await;
    assert_eq!(unknown.0, 422);
    assert_eq!(unknown.1["problems"][0]["code"], "unknown_contribution");

    // no_install_path when install_path is NULL
    let saved_path: String = db
        .read()
        .await
        .query_one("SELECT install_path FROM plugins WHERE id=$1", &[&id])
        .await
        .unwrap()
        .get(0);
    db.read()
        .await
        .execute("UPDATE plugins SET install_path=NULL WHERE id=$1", &[&id])
        .await
        .unwrap();
    let no_path = edit(json!({"id": id, "restore": {"contribution": skill_id}})).await;
    assert_eq!(no_path.0, 422);
    assert_eq!(no_path.1["problems"][0]["code"], "no_install_path");

    // Corrupted snapshot on disk -> source_not_found
    db.read()
        .await
        .execute(
            "UPDATE plugins SET install_path=$2 WHERE id=$1",
            &[&id, &saved_path],
        )
        .await
        .unwrap();
    fs::remove_dir_all(&saved_path).unwrap();
    let corrupt = edit(json!({"id": id, "restore": {"contribution": skill_id}})).await;
    assert_eq!(corrupt.0, 422);
    assert_eq!(corrupt.1["problems"][0]["code"], "source_not_found");

    server.abort();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn disable_remove_and_reenable() {
    support::migrated(exercise_lifecycle);
}

async fn exercise_lifecycle(url: &str, schema: &str) {
    let db = connect(url, schema).await;
    seed(&db).await;
    let db = Arc::new(tokio::sync::RwLock::new(db));
    let storage = hyperidle_domain::temp::TempDir::new().unwrap();
    let (addr, server) = spawn_server(db.clone(), storage.path(), false).await;
    let edit =
        async |input: Value| support::action(addr, "edit_plugin", Some("secret"), input).await;

    let installed = edit(json!({
        "source": {"kind": "bundled", "name": "document-management", "scope": {"kind": "team", "teamId": "t"}}
    }))
    .await;
    assert_eq!(installed.0, 200, "{installed:?}");
    let id = "document-management@t";
    let data = &installed.1["data"];
    let agent_id = contribution(data, "agent", |_| true)["key"]
        .as_str()
        .unwrap()
        .to_owned();
    let wf_id = contribution(data, "workflow", |_| true)["key"]
        .as_str()
        .unwrap()
        .to_owned();
    let doc_id = contribution(data, "document", |c| c["slot"] == "skill")["key"]
        .as_str()
        .unwrap()
        .to_owned();

    // Pin workflow updated_at to an old sentinel so disable must advance it.
    db.read()
        .await
        .execute(
            "UPDATE workflows SET updated_at='2020-01-01T00:00:00.000Z' WHERE id=$1",
            &[&wf_id],
        )
        .await
        .unwrap();

    // Disable: deactivates agent, pauses workflow (advancing updated_at), archives docs.
    let disabled = edit(json!({"id": id, "state": "disabled"})).await;
    assert_eq!(disabled.0, 200, "{disabled:?}");
    assert_eq!(disabled.1["data"]["state"], "disabled");
    assert!(disabled.1["data"]["disabledAt"].is_string());
    {
        let conn = db.read().await;
        let p = conn
            .query_one(
                "SELECT state,disabled_at,removed_at FROM plugins WHERE id=$1",
                &[&id],
            )
            .await
            .unwrap();
        assert_eq!(p.get::<_, &str>(0), "disabled");
        assert!(p.get::<_, Option<&str>>(1).is_some());
        assert!(p.get::<_, Option<&str>>(2).is_none());
        assert_eq!(
            conn.query_one("SELECT status FROM users WHERE id=$1", &[&agent_id])
                .await
                .unwrap()
                .get::<_, &str>(0),
            "inactive"
        );
        let wf = conn
            .query_one(
                "SELECT paused,updated_at FROM workflows WHERE id=$1",
                &[&wf_id],
            )
            .await
            .unwrap();
        assert!(wf.get::<_, bool>(0));
        assert_ne!(
            wf.get::<_, &str>(1),
            "2020-01-01T00:00:00.000Z",
            "disabling must update workflows.updated_at"
        );
        assert_eq!(
            conn.query_one("SELECT status FROM documents WHERE id=$1", &[&doc_id])
                .await
                .unwrap()
                .get::<_, &str>(0),
            "archived"
        );
    }

    // Remove from disabled: returns pre-remove view (disabled), keeps disabled_at, sets removed_at.
    let removed = edit(json!({"id": id, "remove": true})).await;
    assert_eq!(removed.0, 200, "{removed:?}");
    assert_eq!(removed.1["data"]["state"], "disabled");
    {
        let p = db
            .read()
            .await
            .query_one(
                "SELECT state,disabled_at,removed_at,install_path FROM plugins WHERE id=$1",
                &[&id],
            )
            .await
            .unwrap();
        assert_eq!(p.get::<_, &str>(0), "removed");
        assert!(p.get::<_, Option<&str>>(1).is_some());
        assert!(p.get::<_, Option<&str>>(2).is_some());
        assert!(Path::new(p.get::<_, &str>(3)).is_dir());
    }

    // Both remove and restore refuse a removed plugin with plugin_removed.
    for body in [
        json!({"id": id, "remove": true}),
        json!({"id": id, "restore": {"contribution": doc_id}}),
    ] {
        let res = edit(body).await;
        assert_eq!(res.0, 422);
        assert_eq!(res.1["problems"][0]["code"], "plugin_removed");
    }

    // Switching a removed plugin to disabled brings it back as disabled (clears removed_at, keeps contributions off).
    let back_disabled = edit(json!({"id": id, "state": "disabled"})).await;
    assert_eq!(back_disabled.0, 200, "{back_disabled:?}");
    assert_eq!(back_disabled.1["data"]["state"], "disabled");
    {
        let p = db
            .read()
            .await
            .query_one(
                "SELECT state,disabled_at,removed_at FROM plugins WHERE id=$1",
                &[&id],
            )
            .await
            .unwrap();
        assert_eq!(p.get::<_, &str>(0), "disabled");
        assert!(p.get::<_, Option<&str>>(1).is_some());
        assert!(p.get::<_, Option<&str>>(2).is_none());
    }

    // Remove again, then re-enable directly from removed: clears disabled_at & removed_at, revives all contributions,
    // and restore still works against the preserved snapshot directory.
    assert_eq!(edit(json!({"id": id, "remove": true})).await.0, 200);
    let enabled = edit(json!({"id": id, "state": "enabled"})).await;
    assert_eq!(enabled.0, 200, "{enabled:?}");
    assert_eq!(enabled.1["data"]["state"], "enabled");
    assert!(enabled.1["data"]["disabledAt"].is_null());
    {
        let conn = db.read().await;
        let p = conn
            .query_one(
                "SELECT state,disabled_at,removed_at FROM plugins WHERE id=$1",
                &[&id],
            )
            .await
            .unwrap();
        assert_eq!(p.get::<_, &str>(0), "enabled");
        assert!(p.get::<_, Option<&str>>(1).is_none());
        assert!(p.get::<_, Option<&str>>(2).is_none());
        assert_eq!(
            conn.query_one("SELECT status FROM users WHERE id=$1", &[&agent_id])
                .await
                .unwrap()
                .get::<_, &str>(0),
            "active"
        );
        assert!(
            !conn
                .query_one("SELECT paused FROM workflows WHERE id=$1", &[&wf_id])
                .await
                .unwrap()
                .get::<_, bool>(0)
        );
        assert_eq!(
            conn.query_one("SELECT status FROM documents WHERE id=$1", &[&doc_id])
                .await
                .unwrap()
                .get::<_, &str>(0),
            "active"
        );
    }
    assert_eq!(
        support::action(
            addr,
            "edit_document",
            Some("secret"),
            json!({"id": doc_id, "body": "Edited after re-enable"}),
        )
        .await
        .0,
        200
    );
    assert_eq!(
        edit(json!({"id": id, "restore": {"contribution": doc_id}}))
            .await
            .0,
        200
    );

    server.abort();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn rollback_on_failure() {
    support::migrated(exercise_rollback);
}

async fn exercise_rollback(url: &str, schema: &str) {
    let db = connect(url, schema).await;
    seed(&db).await;
    let db = Arc::new(tokio::sync::RwLock::new(db));
    let storage = hyperidle_domain::temp::TempDir::new().unwrap();
    let src = hyperidle_domain::temp::TempDir::new().unwrap();
    let bad_dir = src.path().join("bad");

    // Valid agent + valid first workflow + valid skill, followed by a workflow with an invalid cron schedule.
    write_plugin(
        &bad_dir,
        json!({
            "$schema": SCHEMA,
            "name": "atomic",
            "version": "1.0.0",
            "extensions": {
                "io.hyperidle": {
                    "agents": [
                        {"id": "a1", "name": "Atomic Agent", "discipline": "builder", "agentCategory": "team"}
                    ],
                    "workflows": [
                        {"id": "w1", "name": "Good WF", "agentId": "a1", "schedule": "0 3 * * 0", "prompt": "Good"},
                        {"id": "w2", "name": "Bad WF", "agentId": "a1", "schedule": "not-a-cron", "prompt": "Bad"}
                    ]
                }
            }
        }),
        &[("s1", "Skill body")],
        None,
    );

    let (addr, server) = spawn_server(db.clone(), storage.path(), false).await;
    let edit =
        async |input: Value| support::action(addr, "edit_plugin", Some("secret"), input).await;

    let failed = edit(json!({
        "source": {"kind": "folder", "path": bad_dir.to_str().unwrap(), "scope": {"kind": "team", "teamId": "t"}}
    }))
    .await;
    assert_eq!(failed.0, 500, "{failed:?}");

    // The plugin's own row and folder stand; nothing it adds does.
    {
        let conn = db.read().await;
        assert_eq!(
            conn.query_one("SELECT state FROM plugins WHERE id='atomic@t'", &[])
                .await
                .unwrap()
                .get::<_, &str>(0),
            "enabled"
        );
        for sql in [
            "SELECT count(*) FROM plugin_contributions",
            "SELECT count(*) FROM workflows",
            "SELECT count(*) FROM workflow_steps",
            "SELECT count(*) FROM documents",
            "SELECT count(*) FROM users WHERE id LIKE 'pa_%'",
        ] {
            assert_eq!(
                conn.query_one(sql, &[]).await.unwrap().get::<_, i64>(0),
                0,
                "expected 0 rows for {sql}"
            );
        }
    }
    assert_eq!(install_dirs(storage.path()), ["atomic@t"]);

    // A bad reinstall keeps what the valid one added and takes over the row.
    let good_dir = src.path().join("good");
    write_plugin(
        &good_dir,
        json!({
            "$schema": SCHEMA,
            "name": "atomic",
            "version": "1.0.0",
            "extensions": {
                "io.hyperidle": {
                    "agents": [
                        {"id": "a1", "name": "Atomic Agent", "discipline": "builder", "agentCategory": "team"}
                    ],
                    "workflows": [
                        {"id": "w1", "name": "Good WF", "agentId": "a1", "schedule": "0 3 * * 0", "prompt": "Good"}
                    ]
                }
            }
        }),
        &[("s1", "Skill body")],
        None,
    );
    assert_eq!(
        edit(json!({
            "source": {"kind": "folder", "path": good_dir.to_str().unwrap(), "scope": {"kind": "team", "teamId": "t"}}
        }))
        .await
        .0,
        200
    );

    let failed_v2 = edit(json!({
        "source": {"kind": "folder", "path": bad_dir.to_str().unwrap(), "scope": {"kind": "team", "teamId": "t"}}
    }))
    .await;
    assert_eq!(failed_v2.0, 500, "{failed_v2:?}");
    assert_eq!(install_dirs(storage.path()), ["atomic@t"]);
    let row = db
        .read()
        .await
        .query_one(
            "SELECT source_address,
                    (SELECT count(*) FROM plugin_contributions),
                    (SELECT count(*) FROM workflows)
             FROM plugins WHERE id='atomic@t'",
            &[],
        )
        .await
        .unwrap();
    assert_eq!(row.get::<_, &str>(0), bad_dir.to_str().unwrap());
    // agent + workflow + skill + prompt
    assert_eq!(row.get::<_, i64>(1), 4);
    assert_eq!(row.get::<_, i64>(2), 1);

    // A document write refusal mid-install (e.g. a blank skill title) also returns 500
    // and leaves the plugin row + folder intact with no partial contributions.
    let ws_dir = src.path().join("blank-skill");
    write_plugin(
        &ws_dir,
        json!({"$schema": SCHEMA, "name": "blank-skill", "version": "1.0.0"}),
        &[("   ", "Body")],
        None,
    );
    let failed_doc = edit(json!({
        "source": {"kind": "folder", "path": ws_dir.to_str().unwrap(), "scope": {"kind": "team", "teamId": "t"}}
    }))
    .await;
    assert_eq!(failed_doc.0, 500, "{failed_doc:?}");
    let ws_state: String = db
        .read()
        .await
        .query_one("SELECT state FROM plugins WHERE id='blank-skill@t'", &[])
        .await
        .unwrap()
        .get(0);
    assert_eq!(ws_state, "enabled");
    assert!(storage.path().join("blank-skill@t/plugin.json").is_file());

    server.abort();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn concurrent_installs() {
    support::migrated(exercise_concurrent);
}

async fn exercise_concurrent(url: &str, schema: &str) {
    let db1 = connect(url, schema).await;
    seed(&db1).await;
    let db2 = connect(url, schema).await;
    db2.batch_execute("SET search_path=public").await.unwrap();

    let storage = hyperidle_domain::temp::TempDir::new().unwrap();
    let src = hyperidle_domain::temp::TempDir::new().unwrap();
    let dir_a = src.path().join("a");
    let dir_b = src.path().join("b");
    for (dir, version, skill_body) in [(&dir_a, "1.0.0", "Skill A"), (&dir_b, "2.0.0", "Skill B")] {
        write_plugin(
            dir,
            json!({
                "$schema": SCHEMA,
                "name": "race",
                "version": version,
                "extensions": {
                    "io.hyperidle": {
                        "agents": [
                            {"id": "r1", "name": "Racer", "discipline": "builder", "agentCategory": "team"}
                        ],
                        "workflows": [
                            {"id": "rw1", "name": "Race WF", "agentId": "r1", "schedule": "0 3 * * 0", "prompt": "Race prompt"}
                        ]
                    }
                }
            }),
            &[("race-skill", skill_body)],
            None,
        );
    }

    let db1 = Arc::new(tokio::sync::RwLock::new(db1));
    let db2 = Arc::new(tokio::sync::RwLock::new(db2));
    let (addr1, server1) = spawn_server(db1.clone(), storage.path(), false).await;
    let (addr2, server2) = spawn_server(db2.clone(), storage.path(), false).await;

    // Two separate DB connections concurrently installing the same plugin for the same team.
    let (r1, r2) = tokio::join!(
        support::action(
            addr1,
            "edit_plugin",
            Some("secret"),
            json!({"source":{"kind":"folder","path":dir_a.to_str().unwrap(),"scope":{"kind":"team","teamId":"t"}}})
        ),
        support::action(
            addr2,
            "edit_plugin",
            Some("other-secret"),
            json!({"source":{"kind":"folder","path":dir_b.to_str().unwrap(),"scope":{"kind":"team","teamId":"t"}}})
        )
    );
    assert_eq!(r1.0, 200, "first concurrent install failed: {r1:?}");
    assert_eq!(r2.0, 200, "second concurrent install failed: {r2:?}");

    let row = db1
        .read()
        .await
        .query_one(
            "SELECT version,install_path,state FROM plugins WHERE id='race@t'",
            &[],
        )
        .await
        .unwrap();
    let version: &str = row.get(0);
    let install_path: &str = row.get(1);
    assert!(matches!(version, "1.0.0" | "2.0.0"));
    assert_eq!(row.get::<_, &str>(2), "enabled");
    assert!(Path::new(install_path).join("plugin.json").is_file());
    assert_eq!(install_dirs(storage.path()).len(), 1);
    assert_eq!(
        db1.read()
            .await
            .query_one(
                "SELECT count(*) FROM plugin_contributions WHERE plugin_id='race@t'",
                &[]
            )
            .await
            .unwrap()
            .get::<_, i64>(0),
        4 // agent + workflow + skill + prompt
    );

    // Concurrent installs of the same plugin into two different teams stay isolated.
    let (t1, t2) = tokio::join!(
        support::action(
            addr1,
            "edit_plugin",
            Some("secret"),
            json!({"source":{"kind":"bundled","name":"document-management","scope":{"kind":"team","teamId":"t"}}})
        ),
        support::action(
            addr2,
            "edit_plugin",
            Some("outsider-secret"),
            json!({"source":{"kind":"bundled","name":"document-management","scope":{"kind":"team","teamId":"t_out"}}})
        )
    );
    assert_eq!(t1.0, 200, "{t1:?}");
    assert_eq!(t2.0, 200, "{t2:?}");
    assert_eq!(t1.1["data"]["id"], "document-management@t");
    assert_eq!(t2.1["data"]["id"], "document-management@t_out");

    server1.abort();
    server2.abort();
}
