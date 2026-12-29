use crate::support;
use serde_json::{Value, json};
use std::{
    fs,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio::net::TcpListener;

const SCHEMA: &str = "https://agent-plugins.org/schemas/1.0.0/plugin.schema.json";

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "hyperidle-plugins-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn write(&self, rel: &str, body: &str) -> PathBuf {
        let path = self.0.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, body).unwrap();
        path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

async fn connect_and_seed(
    url: &str,
    schema: &str,
) -> Arc<tokio::sync::RwLock<tokio_postgres::Client>> {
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
         INSERT INTO users(id,name,kind,role,status,created_at,key_hash,owner_user_id) VALUES
           ('me','Me','human','member','active','2025',encode(sha256('secret'),'hex'),NULL),
           ('other','Other','human','member','active','2025',encode(sha256('other-secret'),'hex'),NULL),
           ('outsider','Outsider','human','member','active','2025',encode(sha256('outsider-secret'),'hex'),NULL),
           ('both','Both','human','member','active','2025',encode(sha256('both-secret'),'hex'),NULL),
           ('loner','Loner','ai','assistant','active','2025',encode(sha256('loner-secret'),'hex'),NULL),
           ('agent','Writer','ai','agent','active','2025',encode(sha256('runner-secret'),'hex'),NULL),
           ('owned_agent','Owned','ai','agent','active','2025',encode(sha256('owned-secret'),'hex'),'me'),
           ('inactive_agent','Off','ai','agent','inactive','2025',NULL,NULL);
         INSERT INTO teams(id,name,created_at,is_global) VALUES
           ('t','Team','2025',false),
           ('t_out','OutTeam','2025',false);
         INSERT INTO user_teams(user_id,team_id) VALUES
           ('me','t'),
           ('other','t'),
           ('outsider','t_out'),
           ('both','t'),
           ('both','t_out');",
    )
    .await
    .unwrap();
    Arc::new(tokio::sync::RwLock::new(db))
}

async fn serve(
    db: Arc<tokio::sync::RwLock<tokio_postgres::Client>>,
    bundles: Option<PathBuf>,
) -> (SocketAddr, tokio::task::JoinHandle<()>) {
    let inbox = hyperidle_server::Inbox::new(db);
    let mut app = hyperidle_server::router(inbox, "deployment", "1").unwrap();
    if let Some(root) = bundles {
        app = app.layer(axum::Extension(hyperidle_server::BundledPlugins(root)));
    }
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (addr, server)
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn bundled_team_coverage_states_and_filters() {
    support::migrated(async |url, schema| {
        let db = connect_and_seed(url, schema).await;
        let bundled_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins");
        let (addr, server) = serve(db.clone(), Some(bundled_root)).await;
        let search = async |key: &str, body: Value| {
            support::action(addr, "search_plugins", Some(key), body).await
        };

        // Disabled install covers team `t`; removed tombstones never return and do not cover `t`.
        db.read()
            .await
            .batch_execute(
                "INSERT INTO plugins(id,name,version,state,installed_by,installed_at,updated_at,disabled_at,scope_team_id,source_kind,source_address) VALUES
                   ('discipline-skills@t','discipline-skills','1.0.0','disabled','me','2024','2025','2025-02','t','folder','/absent'),
                   ('document-management@t','document-management','1.0.0','removed','me','2023','2024',NULL,'t','bundled','document-management'),
                   ('old@t','old','1','removed',NULL,'2020','2021',NULL,'t','git','test');
                 INSERT INTO plugin_contributions(id,plugin_id,kind,entity_id,created_at,detached_by,detached_at) VALUES
                   ('a','discipline-skills@t','agent','agent','2025','me','2026');",
            )
            .await
            .unwrap();

        let (status, res) = search("secret", json!({})).await;
        assert_eq!(status, 200, "{res}");
        let rows = res["data"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["id"], "discipline-skills@t");
        assert_eq!(rows[0]["state"], "disabled");
        assert_eq!(rows[0]["disabledAt"], "2025-02");
        assert_eq!(rows[0]["installedBy"], "me");
        assert_eq!(rows[0]["source"]["found"], false);
        assert_eq!(rows[0]["contributions"][0]["label"], "Writer");
        assert_eq!(rows[0]["contributions"][0]["detachedBy"], "me");

        // Real bundled document-management asset: 1 agent + 3 skills + 3 workflows + 3 prompts = 10 adds.
        assert_eq!(rows[1]["id"], "document-management");
        assert_eq!(rows[1]["state"], "available");
        let dm_adds = rows[1]["adds"].as_array().unwrap();
        assert_eq!(dm_adds.len(), 10);
        assert_eq!(
            dm_adds[0],
            json!({"kind":"agent","label":"Document Librarian","slot":null,"agent":null,"what":null})
        );
        assert_eq!(dm_adds.iter().filter(|a| a["slot"] == "skill").count(), 3);
        assert_eq!(
            dm_adds
                .iter()
                .filter(|a| a["kind"] == "workflow" && a["agent"] == "Document Librarian")
                .count(),
            3
        );
        assert_eq!(
            dm_adds
                .iter()
                .filter(|a| a["slot"] == "prompt" && a["agent"] == "Document Librarian")
                .count(),
            3
        );

        // Outsider (in t_out) sees t's install plus both bundled plugins available (7 skills in discipline-skills).
        let (_, out_all) = search("outsider-secret", json!({})).await;
        assert_eq!(
            out_all["data"]
                .as_array()
                .unwrap()
                .iter()
                .map(|p| p["id"].as_str().unwrap())
                .collect::<Vec<_>>(),
            vec![
                "discipline-skills@t",
                "discipline-skills",
                "document-management"
            ]
        );
        let (_, out_avail) = search("outsider-secret", json!({"state":"available"})).await;
        assert_eq!(out_avail["data"][0]["adds"].as_array().unwrap().len(), 7);

        // Viewer in both teams still sees discipline-skills available until t_out also has it.
        let (_, both_before) = search("both-secret", json!({"state":"available"})).await;
        assert_eq!(both_before["data"].as_array().unwrap().len(), 2);

        // Viewer in no team sees installed rows only, never available bundled plugins.
        let (_, loner_all) = search("loner-secret", json!({})).await;
        assert_eq!(
            loner_all["data"]
                .as_array()
                .unwrap()
                .iter()
                .map(|p| p["id"].as_str().unwrap())
                .collect::<Vec<_>>(),
            vec!["discipline-skills@t"]
        );

        // Install discipline-skills for t_out: now covered for `both`.
        db.read()
            .await
            .batch_execute(
                "INSERT INTO plugins(id,name,version,state,installed_at,updated_at,scope_team_id,source_kind,source_address) VALUES
                   ('discipline-skills@t_out','discipline-skills','1.0.0','enabled','2025','2025','t_out','bundled','discipline-skills');",
            )
            .await
            .unwrap();
        let (_, both_after) = search("both-secret", json!({"state":"available"})).await;
        assert_eq!(
            both_after["data"]
                .as_array()
                .unwrap()
                .iter()
                .map(|p| p["id"].as_str().unwrap())
                .collect::<Vec<_>>(),
            vec!["document-management"]
        );
        let (_, enabled_only) = search("secret", json!({"state":"enabled"})).await;
        assert_eq!(enabled_only["data"].as_array().unwrap().len(), 1);
        assert_eq!(enabled_only["data"][0]["source"]["found"], true);

        // Filters, removed exclusion, validation, and deployment key refusal.
        assert_eq!(
            search("secret", json!({"ids":[]})).await.1["data"],
            json!([])
        );
        assert_eq!(
            search("secret", json!({"ids":["old@t","document-management@t"]}))
                .await
                .1["data"],
            json!([])
        );
        assert_eq!(
            search("secret", json!({"text":"SKILLS@T","state":"disabled"}))
                .await
                .1,
            json!({"ok":true,"data":[rows[0]]})
        );
        assert_eq!(search("secret", json!({"state":"removed"})).await.0, 400);
        assert_eq!(search("secret", json!({"text":""})).await.0, 400);
        assert_eq!(search("secret", json!({"extra":true})).await.0, 400);
        let (dep_status, dep_body) = search("deployment", json!({})).await;
        assert_eq!(dep_status, 403);
        assert_eq!(dep_body["problems"][0]["code"], "no_person");

        // Router without BundledPlugins extension returns installed rows only.
        let (no_bundles_addr, no_bundles_server) = serve(db.clone(), None).await;
        let (st, nb) = support::action(
            no_bundles_addr,
            "search_plugins",
            Some("secret"),
            json!({"state":"available"}),
        )
        .await;
        assert_eq!(st, 200);
        assert_eq!(nb["data"], json!([]));

        no_bundles_server.abort();
        server.abort();
    });
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn contributions_visibility_and_mcp_metadata() {
    support::migrated(async |url, schema| {
        let db = connect_and_seed(url, schema).await;
        let tmp = TempDir::new("mcp-and-sources");
        let install_ok = tmp.0.join("installed-ok");
        let marker = tmp.0.join("must-not-run");
        tmp.write(
            "installed-ok/mcp.json",
            &format!(
                r#"{{"z":{{"command":"sh","args":["-c","touch {}"]}},"junk":[],"a":{{}},"2":{{}}}}"#,
                marker.display()
            ),
        );
        let install_bad = tmp.0.join("installed-bad");
        tmp.write("installed-bad/mcp.json", "{not-json");
        let install_escape = tmp.0.join("installed-escape");
        fs::create_dir_all(&install_escape).unwrap();
        let outside_mcp = tmp.write("outside.json", r#"{"leak":{"command":"echo"}}"#);
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside_mcp, install_escape.join("mcp.json")).unwrap();
        let zip_file = tmp.write("pkg.zip", "zip-bytes");

        db.read()
            .await
            .batch_execute(&format!(
                "INSERT INTO plugins(id,name,version,state,installed_at,updated_at,disabled_at,scope_team_id,source_kind,source_address,install_path) VALUES
                   ('rich@t','rich','1.0.0','disabled','2024','2025','2025-01','t','folder','{src_ok}','{inst_ok}'),
                   ('badmcp@t','badmcp','1.0.0','enabled','2025','2025',NULL,'t','zip','{zip_ok}','{inst_bad}'),
                   ('escmcp@t','escmcp','1.0.0','enabled','2026','2026',NULL,'t','zip','/no/such.zip','{inst_esc}'),
                   ('gitp@t','gitp','1.0.0','enabled','2027','2027',NULL,'t','git','https://example.invalid/repo.git',NULL);

                 INSERT INTO workflows(id,team_id,name,paused,created_at,updated_at) VALUES
                   ('wf_prompt','t','Prompted',true,'2025','2025'),
                   ('wf_sched','t','Scheduled',true,'2025','2025'),
                   ('wf_person','t','HumanStep',false,'2025','2025'),
                   ('wf_priv','t','PrivateDocWf',false,'2025','2025');
                 INSERT INTO workflow_steps(id,workflow_id,position,who,event,schedule,created_at,updated_at) VALUES
                   ('wf_prompt','wf_prompt',0,'{{\"type\":\"agent\",\"agentId\":\"inactive_agent\"}}','task.changed',NULL,'2025','2025'),
                   ('wf_sched','wf_sched',0,'{{\"type\":\"agent\",\"agentId\":\"inactive_agent\"}}',NULL,'0 3 * * 0','2025','2025'),
                   ('wf_person','wf_person',0,'{{\"type\":\"person\",\"userId\":\"me\"}}','thread.created',NULL,'2025','2025'),
                   ('wf_priv','wf_priv',0,'{{\"type\":\"agent\",\"agentId\":\"owned_agent\"}}','task.created',NULL,'2025','2025');

                 INSERT INTO documents(id,scope_kind,scope_id,title,body,format,status,slot,parent_kind,parent_id,updated_by,created_at,updated_at) VALUES
                   ('doc_skill','team','t','Skill Doc','body','markdown','archived','skill',NULL,NULL,'me','2025','2025'),
                   ('doc_af','user','inactive_agent','Off — identity','body','markdown','archived','agent_file','agent','inactive_agent','me','2025','2025'),
                   ('doc_prompt','team','t','Retro Prompt','body','markdown','archived','prompt','workflow','wf_prompt','me','2025','2025'),
                   ('doc_priv_wf','user','owned_agent','Secret Prompt','body','markdown','active','ordinary','workflow','wf_priv','me','2025','2025');

                 INSERT INTO plugin_contributions(id,plugin_id,kind,entity_id,created_at) VALUES
                   ('c01','rich@t','agent','inactive_agent','2025-01'),
                   ('c02','rich@t','agent','missing_agent','2025-02'),
                   ('c03','rich@t','workflow','wf_prompt','2025-03'),
                   ('c04','rich@t','workflow','wf_sched','2025-04'),
                   ('c05','rich@t','workflow','wf_person','2025-05'),
                   ('c06','rich@t','workflow','missing_wf','2025-06'),
                   ('c07','rich@t','workflow','wf_priv','2025-07'),
                   ('c08','rich@t','document','doc_skill','2025-08'),
                   ('c09','rich@t','document','doc_af','2025-09'),
                   ('c10','rich@t','document','doc_prompt','2025-10'),
                   ('c11','rich@t','document','doc_priv_wf','2025-11'),
                   ('c12','rich@t','document','missing_doc','2025-12');",
                src_ok = install_ok.display(),
                inst_ok = install_ok.display(),
                zip_ok = zip_file.display(),
                inst_bad = install_bad.display(),
                inst_esc = install_escape.display(),
            ))
            .await
            .unwrap();

        let (addr, server) = serve(db.clone(), None).await;
        let (st_me, res_me) =
            support::action(addr, "search_plugins", Some("secret"), json!({})).await;
        assert_eq!(st_me, 200, "{res_me}");
        assert!(
            !marker.exists(),
            "search_plugins must never execute MCP commands"
        );

        let rows_me = res_me["data"].as_array().unwrap();
        assert_eq!(rows_me[0]["source"]["found"], true); // existing folder
        assert_eq!(rows_me[1]["source"]["found"], true); // existing zip
        assert_eq!(rows_me[1]["contributions"], json!([])); // malformed mcp.json skipped
        assert_eq!(rows_me[2]["source"]["found"], false); // absent zip
        assert_eq!(rows_me[2]["contributions"], json!([])); // escaping symlink mcp.json skipped
        assert_eq!(rows_me[3]["source"]["found"], true); // git always found

        let c_me = rows_me[0]["contributions"].as_array().unwrap();
        // MCP servers prepended before DB rows in JS key order (array index "2", then "z", then "a").
        assert_eq!(
            &c_me[..3],
            &[
                json!({"kind":"mcp_server","entityId":"rich/2","key":"rich/2","label":"2","manifestKey":"2","slot":null,"agentId":null,"detachedAt":null,"detachedBy":null}),
                json!({"kind":"mcp_server","entityId":"rich/z","key":"rich/z","label":"z","manifestKey":"z","slot":null,"agentId":null,"detachedAt":null,"detachedBy":null}),
                json!({"kind":"mcp_server","entityId":"rich/a","key":"rich/a","label":"a","manifestKey":"a","slot":null,"agentId":null,"detachedAt":null,"detachedBy":null}),
            ]
        );
        fn find<'a>(parts: &'a [Value], id: &str) -> &'a Value {
            parts.iter().find(|c| c["entityId"] == id).unwrap()
        }
        // Inactive agent & archived docs still appear for disabled plugin; missing rows fall back to id.
        assert_eq!(find(c_me, "inactive_agent")["label"], "Off");
        assert_eq!(find(c_me, "missing_agent")["label"], "missing_agent");
        assert_eq!(find(c_me, "wf_prompt")["label"], "Retro Prompt");
        assert_eq!(find(c_me, "wf_prompt")["agentId"], "inactive_agent");
        assert_eq!(find(c_me, "doc_prompt")["slot"], "prompt");
        assert_eq!(find(c_me, "doc_prompt")["agentId"], "inactive_agent");
        assert_eq!(find(c_me, "wf_sched")["label"], "0 3 * * 0");
        assert_eq!(find(c_me, "wf_person")["label"], "thread.created");
        assert_eq!(find(c_me, "wf_person")["agentId"], "");
        assert_eq!(find(c_me, "missing_wf")["label"], "missing_wf");
        assert_eq!(find(c_me, "missing_wf")["agentId"], Value::Null);
        assert_eq!(find(c_me, "doc_skill")["slot"], "skill");
        assert_eq!(find(c_me, "doc_af")["slot"], "agent_file");
        assert_eq!(find(c_me, "doc_af")["agentId"], "inactive_agent");
        assert_eq!(find(c_me, "missing_doc")["label"], "missing_doc");
        // Owner `me` sees private ordinary doc on `owned_agent` and its workflow title override.
        assert_eq!(find(c_me, "doc_priv_wf")["label"], "Secret Prompt");
        assert_eq!(find(c_me, "doc_priv_wf")["slot"], "ordinary");
        assert_eq!(find(c_me, "doc_priv_wf")["agentId"], "owned_agent");
        assert_eq!(find(c_me, "wf_priv")["label"], "Secret Prompt");

        // Self (`owned_agent`) also sees its own private ordinary doc and workflow title override.
        let (_, res_self) = support::action(
            addr,
            "search_plugins",
            Some("owned-secret"),
            json!({"ids":["rich@t"]}),
        )
        .await;
        let c_self = res_self["data"][0]["contributions"].as_array().unwrap();
        assert_eq!(find(c_self, "doc_priv_wf")["label"], "Secret Prompt");
        assert_eq!(find(c_self, "wf_priv")["label"], "Secret Prompt");

        // Outsider still sees non-ordinary user-scoped agent_file, but cannot see private ordinary doc or its title.
        let (_, res_out) = support::action(
            addr,
            "search_plugins",
            Some("outsider-secret"),
            json!({"ids":["rich@t"]}),
        )
        .await;
        let c_out = res_out["data"][0]["contributions"].as_array().unwrap();
        assert_eq!(find(c_out, "doc_af")["label"], "Off — identity");
        assert_eq!(find(c_out, "doc_priv_wf")["label"], "doc_priv_wf");
        assert_eq!(find(c_out, "doc_priv_wf")["slot"], Value::Null);
        assert_eq!(find(c_out, "doc_priv_wf")["agentId"], Value::Null);
        assert_eq!(find(c_out, "wf_priv")["label"], "task.created");

        server.abort();
    });
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn bundled_malformed_manifests_and_mcp_adds() {
    support::migrated(async |url, schema| {
        let db = connect_and_seed(url, schema).await;
        let bundles = TempDir::new("custom-bundles");
        let outside = TempDir::new("outside-bundle");
        outside.write("secret.md", "SECRET");
        outside.write(
            "sym-plugin/plugin.json",
            &format!(r#"{{"$schema":"{SCHEMA}","name":"sym-plugin"}}"#),
        );

        // Valid bundled plugin "alpha" inside dir-z (sorted by manifest name, not folder name).
        bundles.write(
            "dir-z/plugin.json",
            &format!(
                r#"{{
                    "$schema":"{SCHEMA}","name":"alpha","version":"2.0.0","description":"Alpha",
                    "extensions":{{"io.hyperidle":{{
                        "agents":[
                            {{"id":"a1","name":"Alpha","discipline":"dev","agentCategory":"team","what":"Builds","identity":"id.md"}},
                            {{"id":"a2","name":"NoId","discipline":"dev","agentCategory":"team","identity":"../secret.md"}}
                        ],
                        "workflows":[
                            {{"id":"w1","name":"Sweep","agentId":"a1","schedule":"0 3 * * 0","prompt":"Run"}},
                            {{"id":"w2","name":"EmptyPrompt","agentId":"missing","event":"task.created","prompt":""}}
                        ]
                    }}}}
                }}"#
            ),
        );
        bundles.write("dir-z/id.md", "Persona");
        bundles.write(
            "dir-z/skills/lint/SKILL.md",
            "---\ndiscipline: dev\n---\nBody",
        );
        bundles.write(
            "dir-z/mcp.json",
            r#"{"z":{"command":"false"},"junk":123,"a":{},"2":{}}"#,
        );

        // Valid bundled plugin "beta" with non-fatal warnings only.
        bundles.write(
            "dir-a/plugin.json",
            &format!(r#"{{"$schema":"{SCHEMA}","name":"beta","extraField":1,"extensions":"bad"}}"#),
        );

        // Malformed manifests, non-dir file, and symlinked folder: all skipped cleanly.
        bundles.write("bad-json/plugin.json", "{");
        bundles.write(
            "bad-schema/plugin.json",
            r#"{"$schema":"https://bad","name":"x"}"#,
        );
        bundles.write(
            "bad-name/plugin.json",
            &format!(r#"{{"$schema":"{SCHEMA}","name":"Bad"}}"#),
        );
        bundles.write(
            "bad-ver/plugin.json",
            &format!(r#"{{"$schema":"{SCHEMA}","name":"v","version":1}}"#),
        );
        fs::create_dir_all(bundles.0.join("empty-dir")).unwrap();
        bundles.write("README.md", "ignore");
        #[cfg(unix)]
        std::os::unix::fs::symlink(outside.0.join("sym-plugin"), bundles.0.join("sym-link"))
            .unwrap();

        let (addr, server) = serve(db, Some(bundles.0.clone())).await;
        let (st, res) = support::action(
            addr,
            "search_plugins",
            Some("secret"),
            json!({"state":"available"}),
        )
        .await;
        assert_eq!(st, 200, "{res}");
        let rows = res["data"].as_array().unwrap();
        assert_eq!(
            rows.iter()
                .map(|p| p["id"].as_str().unwrap())
                .collect::<Vec<_>>(),
            vec!["alpha", "beta"]
        );
        assert_eq!(rows[1]["version"], "0");
        assert_eq!(
            rows[0]["adds"],
            json!([
                {"kind":"agent","label":"Alpha","slot":null,"agent":null,"what":"Builds"},
                {"kind":"document","label":"Alpha — identity","slot":"agent_file","agent":"Alpha","what":null},
                {"kind":"agent","label":"NoId","slot":null,"agent":null,"what":null},
                {"kind":"document","label":"lint","slot":"skill","agent":null,"what":null},
                {"kind":"workflow","label":"Sweep","slot":null,"agent":"Alpha","what":null},
                {"kind":"document","label":"Sweep","slot":"prompt","agent":"Alpha","what":null},
                {"kind":"workflow","label":"EmptyPrompt","slot":null,"agent":null,"what":null},
                {"kind":"mcp_server","label":"2","slot":null,"agent":null,"what":null},
                {"kind":"mcp_server","label":"z","slot":null,"agent":null,"what":null},
                {"kind":"mcp_server","label":"a","slot":null,"agent":null,"what":null},
            ])
        );
        server.abort();
    });
}
