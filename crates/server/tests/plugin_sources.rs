mod support;

use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};
use tokio::net::TcpListener;

const SCHEMA: &str = "https://agent-plugins.org/schemas/1.0.0/plugin.schema.json";

fn run_ok(cmd: &mut Command) {
    let out = cmd.stdin(Stdio::null()).output().unwrap();
    assert!(
        out.status.success(),
        "command failed: {cmd:?}\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

fn write_manifest(dir: &Path, body: Value) {
    fs::create_dir_all(dir).unwrap();
    fs::write(dir.join("plugin.json"), body.to_string()).unwrap();
}

fn sample_manifest(name: &str, version: &str) -> Value {
    json!({
        "$schema": SCHEMA,
        "name": name,
        "version": version,
        "description": format!("Sample {name} {version}")
    })
}

fn make_zip(src: &Path, archive: &Path) {
    run_ok(
        Command::new("zip")
            .current_dir(src)
            .args(["-q", "-r"])
            .arg(archive)
            .arg("."),
    );
}

fn make_git_repo(src: &Path) -> String {
    run_ok(Command::new("git").current_dir(src).args(["init", "-q"]));
    run_ok(Command::new("git").current_dir(src).args(["add", "."]));
    run_ok(Command::new("git").current_dir(src).args([
        "-c",
        "user.email=test@example.invalid",
        "-c",
        "user.name=test",
        "-c",
        "commit.gpgsign=false",
        "commit",
        "-q",
        "-m",
        "init",
    ]));
    format!("file://{}", src.canonicalize().unwrap().display())
}

fn scratch_entries() -> BTreeSet<String> {
    fs::read_dir(std::env::temp_dir())
        .unwrap()
        .filter_map(|e| {
            let name = e.ok()?.file_name().to_string_lossy().into_owned();
            name.starts_with("hi-plugin-").then_some(name)
        })
        .collect()
}

async fn setup_db(
    url: &str,
    schema: &str,
) -> std::sync::Arc<tokio::sync::RwLock<tokio_postgres::Client>> {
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
           ('sys','System','ai','system','active','2025',NULL),
           ('system:propagation','HyperIdle','ai','system','active','2025',NULL);
         INSERT INTO teams(id,name,created_at,is_global) VALUES
           ('t','Team','2025',false),
           ('t2','Team Two','2025',false);
         INSERT INTO user_teams(user_id,team_id) VALUES
           ('me','t'),
           ('me','t2');",
    )
    .await
    .unwrap();
    std::sync::Arc::new(tokio::sync::RwLock::new(db))
}

async fn start_server(
    db: std::sync::Arc<tokio::sync::RwLock<tokio_postgres::Client>>,
    bundles: Option<PathBuf>,
    issuer: Option<&str>,
) -> (std::net::SocketAddr, tokio::task::JoinHandle<()>) {
    let inbox = hyperidle_server::Inbox::new(db);
    let mut app = match issuer {
        Some(issuer) => {
            hyperidle_server::shared_router(inbox, "deployment", "1", issuer, "desktop")
        }
        None => hyperidle_server::router(inbox, "deployment", "1"),
    }
    .unwrap();
    if let Some(dir) = bundles {
        app = app.bundled(hyperidle_server::BundledPlugins(dir));
    }
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(hyperidle_server::serve(listener, app));
    (addr, server)
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn shared_server_allows_bundled_only_before_io() {
    support::migrated(run_shared_server_test);
}

async fn run_shared_server_test(url: &str, schema: &str) {
    let db = setup_db(url, schema).await;
    // A shared server knows people by their sign-in.
    db.read()
        .await
        .batch_execute(
            "UPDATE users SET oidc_issuer='https://id.example.invalid',oidc_subject='me' WHERE id='me';
             INSERT INTO device_sessions(user_id,key_hash,issuer,subject,sid,issued)
             VALUES('me',encode(sha256('secret'),'hex'),'https://id.example.invalid','me','s',0);",
        )
        .await
        .unwrap();
    let tmp = hyperidle_domain::temp::TempDir::new().unwrap();
    let bundled_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins");

    // Local valid folder source to prove shared server refuses even valid sources before IO.
    let local_src = tmp.path().join("local-plugin");
    write_manifest(&local_src, sample_manifest("local-p", "1.0.0"));
    let zip_path = tmp.path().join("local.zip");
    make_zip(&local_src, &zip_path);
    let git_url = make_git_repo(&local_src);

    let (addr, server) = start_server(
        db.clone(),
        Some(bundled_dir),
        Some("https://id.example.invalid"),
    )
    .await;

    let edit =
        async |input: Value| support::action(addr, "edit_plugin", Some("secret"), input).await;

    let scratch_before = scratch_entries();
    // Even with an unknown team, shared server must refuse external sources first (matching TS)
    // and perform zero filesystem / git / unzip IO.
    for source in [
        json!({"kind":"folder","path":local_src,"scope":{"kind":"team","teamId":"missing-team"}}),
        json!({"kind":"folder","path":local_src,"scope":{"kind":"team","teamId":"t"}}),
        json!({"kind":"zip","path":zip_path,"scope":{"kind":"team","teamId":"t"}}),
        json!({"kind":"git","url":git_url,"scope":{"kind":"team","teamId":"t"}}),
    ] {
        let (status, body) = edit(json!({"source": source})).await;
        assert_eq!(status, 422, "{body:?}");
        assert_eq!(body["problems"][0]["code"], "install_failed", "{body:?}");
        assert!(
            body["problems"][0]["message"]
                .as_str()
                .unwrap_or_default()
                .to_lowercase()
                .contains("shared server"),
            "{body:?}"
        );
    }
    assert_eq!(scratch_entries(), scratch_before);
    let count: i64 = db
        .read()
        .await
        .query_one("SELECT count(*) FROM plugins", &[])
        .await
        .unwrap()
        .get(0);
    assert_eq!(count, 0);

    // Bundled plugin install succeeds on shared server.
    let (status, body) = edit(json!({
            "source": {"kind":"bundled","name":"document-management","scope":{"kind":"team","teamId":"t"}}
        }))
        .await;
    assert_eq!(status, 200, "{body:?}");
    assert_eq!(body["data"]["id"], "document-management@t");

    // A bundled name is not a path.
    let (status, body) = edit(json!({
            "source": {"kind":"bundled","name":"../document-management","scope":{"kind":"team","teamId":"t"}}
        }))
        .await;
    assert_eq!(status, 422, "{body:?}");
    assert_eq!(body["problems"][0]["code"], "install_failed");

    server.abort();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn an_unknown_team_is_refused_before_anything_is_written() {
    support::migrated(run_unknown_team_test);
}

async fn run_unknown_team_test(url: &str, schema: &str) {
    let db = setup_db(url, schema).await;
    let tmp = hyperidle_domain::temp::TempDir::new().unwrap();
    let src = tmp.path().join("crafted");
    write_manifest(&src, sample_manifest("crafted-team", "1.0.0"));

    let (addr, server) = start_server(db.clone(), None, None).await;

    let (status, body) = support::action(
        addr,
        "edit_plugin",
        Some("secret"),
        json!({
            "source": {
                "kind": "folder",
                "path": src,
                "scope": {"kind": "team", "teamId": "../../../precious"}
            }
        }),
    )
    .await;
    assert_eq!(status, 422, "{body:?}");
    assert_eq!(body["problems"][0]["code"], "unknown_team", "{body:?}");
    assert_eq!(body["problems"][0]["path"], "source.scope.teamId");
    let count: i64 = db
        .read()
        .await
        .query_one("SELECT count(*) FROM plugins", &[])
        .await
        .unwrap()
        .get(0);
    assert_eq!(count, 0);

    server.abort();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn folder_zip_and_git_sources_stage_and_handle_edge_cases() {
    support::migrated(run_sources_test);
}

async fn run_sources_test(url: &str, schema: &str) {
    let db = setup_db(url, schema).await;
    let tmp = hyperidle_domain::temp::TempDir::new().unwrap();
    let (addr, server) = start_server(db.clone(), None, None).await;
    let edit =
        async |input: Value| support::action(addr, "edit_plugin", Some("secret"), input).await;

    // 1. Folder source with mcp.json and skill, plus a .git dir.
    let folder_src = tmp.path().join("folder-plugin");
    write_manifest(&folder_src, sample_manifest("folder-p", "1.0.0"));
    fs::create_dir_all(folder_src.join("skills/greet")).unwrap();
    fs::write(folder_src.join("skills/greet/SKILL.md"), "# Greet\nHello").unwrap();
    fs::write(
        folder_src.join("mcp.json"),
        r#"{"srv":{"command":"${PLUGIN_ROOT}/bin/run"}}"#,
    )
    .unwrap();
    fs::create_dir_all(folder_src.join(".git")).unwrap();
    fs::write(folder_src.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();

    let (status, body) = edit(json!({
        "source": {"kind":"folder","path":folder_src,"scope":{"kind":"team","teamId":"t"}}
    }))
    .await;
    assert_eq!(status, 200, "{body:?}");
    assert_eq!(body["data"]["id"], "folder-p@t");
    assert_eq!(body["data"]["source"]["kind"], "folder");
    assert_eq!(body["data"]["source"]["found"], true);
    let contribs = body["data"]["contributions"].as_array().unwrap();
    assert!(
        contribs
            .iter()
            .any(|c| c["kind"] == "mcp_server" && c["label"] == "srv")
    );
    // 2. Zip source: a read-only directory inside it must not leak scratch.
    let scratch_before = scratch_entries();
    let decoy_src = tmp.path().join("decoy-src");
    write_manifest(&decoy_src, sample_manifest("wrong-decoy", "1.0.0"));

    let real_zip_src = tmp.path().join("real-zip-src");
    write_manifest(&real_zip_src, sample_manifest("zip-p", "1.0.0"));
    let ro_dir = real_zip_src.join("skills/locked");
    fs::create_dir_all(&ro_dir).unwrap();
    fs::write(ro_dir.join("SKILL.md"), "# Locked\nRead-only dir").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&ro_dir, fs::Permissions::from_mode(0o555)).unwrap();
    }
    let bracket_zip = tmp.path().join("plug[1].zip");
    make_zip(&real_zip_src, &bracket_zip);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&ro_dir, fs::Permissions::from_mode(0o755)).unwrap();
    }

    let (status, body) = edit(json!({
        "source": {"kind":"zip","path":bracket_zip,"scope":{"kind":"team","teamId":"t"}}
    }))
    .await;
    assert_eq!(status, 200, "{body:?}");
    assert_eq!(body["data"]["id"], "zip-p@t");
    assert_eq!(
        scratch_entries(),
        scratch_before,
        "zip with read-only dir must not leak scratch"
    );

    // Encrypted zip must fail quickly rather than hanging on a tty password prompt.
    let enc_zip = tmp.path().join("encrypted.zip");
    run_ok(
        Command::new("zip")
            .current_dir(&decoy_src)
            .args(["-q", "-P", "secret"])
            .arg(&enc_zip)
            .arg("plugin.json"),
    );
    let enc_res = tokio::time::timeout(
        Duration::from_secs(4),
        edit(json!({
            "source": {"kind":"zip","path":enc_zip,"scope":{"kind":"team","teamId":"t"}}
        })),
    )
    .await
    .expect("encrypted zip must fail promptly instead of hanging");
    assert_eq!(enc_res.0, 422, "{:?}", enc_res.1);
    assert_eq!(enc_res.1["problems"][0]["code"], "install_failed");
    assert_eq!(scratch_entries(), scratch_before);

    // 3. Git source from file:// URL cleans scratch.
    let git_src = tmp.path().join("git-plugin");
    write_manifest(&git_src, sample_manifest("git-p", "1.0.0"));
    let git_url = make_git_repo(&git_src);

    let (status, body) = edit(json!({
        "source": {"kind":"git","url":git_url,"scope":{"kind":"team","teamId":"t"}}
    }))
    .await;
    assert_eq!(status, 200, "{body:?}");
    assert_eq!(body["data"]["id"], "git-p@t");
    assert_eq!(body["data"]["source"]["kind"], "git");
    assert_eq!(body["data"]["source"]["found"], true);
    assert_eq!(scratch_entries(), scratch_before);

    // A failed git clone cleans scratch and installs nothing.
    let installs = async || -> i64 {
        db.read()
            .await
            .query_one("SELECT count(*) FROM plugins", &[])
            .await
            .unwrap()
            .get(0)
    };
    let before = installs().await;
    let (status, body) = edit(json!({
        "source": {
            "kind": "git",
            "url": format!("file://{}", tmp.path().join("no-such-repo").display()),
            "scope": {"kind": "team", "teamId": "t"}
        }
    }))
    .await;
    assert_eq!(status, 422, "{body:?}");
    assert_eq!(body["problems"][0]["code"], "install_failed");
    assert_eq!(installs().await, before);
    assert_eq!(scratch_entries(), scratch_before);

    // Zip with plugin.json only in a subdirectory, or path that is a directory, fails cleanly.
    let nested_src = tmp.path().join("nested-zip-src");
    write_manifest(
        &nested_src.join("subdir"),
        sample_manifest("nested-p", "1.0.0"),
    );
    let nested_zip = tmp.path().join("nested.zip");
    make_zip(&nested_src, &nested_zip);
    for bad_zip in [nested_zip.as_path(), folder_src.as_path()] {
        let (status, body) = edit(json!({
            "source": {"kind":"zip","path":bad_zip,"scope":{"kind":"team","teamId":"t"}}
        }))
        .await;
        assert_eq!(status, 422, "{body:?}");
        assert_eq!(body["problems"][0]["code"], "install_failed");
    }
    assert_eq!(installs().await, before);
    assert_eq!(scratch_entries(), scratch_before);

    // A link out of the plugin is not read; the rest installs.
    let sym_src = tmp.path().join("sym-plugin");
    write_manifest(&sym_src, sample_manifest("sym-p", "1.0.0"));
    fs::create_dir_all(sym_src.join("skills/own")).unwrap();
    fs::create_dir_all(sym_src.join("skills/leak")).unwrap();
    fs::write(sym_src.join("skills/own/SKILL.md"), "own").unwrap();
    std::os::unix::fs::symlink(
        folder_src.join("skills/greet/SKILL.md"),
        sym_src.join("skills/leak/SKILL.md"),
    )
    .unwrap();
    let (status, body) = edit(json!({
        "source": {"kind":"folder","path":sym_src,"scope":{"kind":"team","teamId":"t"}}
    }))
    .await;
    assert_eq!(status, 200, "{body:?}");
    let labels: Vec<_> = body["data"]["contributions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| &c["label"])
        .collect();
    assert_eq!(labels, ["own"]);

    // Deleting the folder source does not break restore, and reports found: false.
    let skill_key = contribs.iter().find(|c| c["slot"] == "skill").unwrap()["key"].clone();
    fs::remove_dir_all(&folder_src).unwrap();
    assert_eq!(
        support::action(
            addr,
            "edit_document",
            Some("secret"),
            json!({"id": skill_key, "body": "Edited"})
        )
        .await
        .0,
        200
    );
    let (status, body) = edit(json!({
        "id": "folder-p@t",
        "restore": {"contribution": skill_key}
    }))
    .await;
    assert_eq!(status, 200, "{body:?}");
    assert_eq!(body["data"]["source"]["found"], false);
    let restored_body: String = db
        .read()
        .await
        .query_one(
            "SELECT body FROM documents WHERE id=$1",
            &[&skill_key.as_str().unwrap()],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(restored_body, "# Greet\nHello");

    // Restore gives what was read, whatever it was: odd bytes, a link inside the plugin, and
    // an MCP server named with a NUL.
    let odd = tmp.path().join("odd-plugin");
    write_manifest(&odd, sample_manifest("odd-p", "1.0.0"));
    fs::create_dir_all(odd.join("real")).unwrap();
    fs::create_dir_all(odd.join("skills")).unwrap();
    fs::write(
        odd.join("real/SKILL.md"),
        b"\xef\xbb\xbfcafe\xcc\x81 \xff \xe2\x80\xa8 end",
    )
    .unwrap();
    std::os::unix::fs::symlink("../real", odd.join("skills/inner")).unwrap();
    fs::write(odd.join("mcp.json"), "{\"z\\u0000\u{e9}\":{},\"a\":{}}").unwrap();
    let (status, body) = edit(json!({
        "source": {"kind":"folder","path":odd,"scope":{"kind":"team","teamId":"t"}}
    }))
    .await;
    assert_eq!(status, 200, "{body:?}");
    let parts = body["data"]["contributions"].as_array().unwrap();
    assert_eq!([&parts[0]["label"], &parts[1]["label"]], ["z\0\u{e9}", "a"]);
    let linked = parts[2]["key"].as_str().unwrap().to_owned();
    fs::remove_dir_all(&odd).unwrap();
    let edited = json!({"id": linked, "body": "Edited"});
    assert_eq!(
        support::action(addr, "edit_document", Some("secret"), edited)
            .await
            .0,
        200
    );
    let (status, body) = edit(json!({"id":"odd-p@t","restore":{"contribution":linked}})).await;
    assert_eq!(status, 200, "{body:?}");
    let text: String = db
        .read()
        .await
        .query_one("SELECT body FROM documents WHERE id=$1", &[&linked])
        .await
        .unwrap()
        .get(0);
    assert_eq!(text, "\u{feff}cafe\u{301} \u{fffd} \u{2028} end");

    // A plugin too large to keep is refused as a whole.
    let large = tmp.path().join("large-plugin");
    write_manifest(&large, sample_manifest("large-p", "1.0.0"));
    fs::create_dir_all(large.join("skills/s")).unwrap();
    fs::write(large.join("skills/s/SKILL.md"), "a".repeat(32 << 20)).unwrap();
    let before = installs().await;
    let (status, body) = edit(json!({
        "source": {"kind":"folder","path":large,"scope":{"kind":"team","teamId":"t"}}
    }))
    .await;
    assert_eq!(status, 422, "{body:?}");
    assert_eq!(body["problems"][0]["code"], "install_failed");
    let message = body["problems"][0]["message"].as_str().unwrap();
    assert!(message.starts_with("Plugin is too large"), "{message}");
    assert_eq!(installs().await, before);

    server.abort();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn reinstall_replaces_what_is_kept_and_a_refused_source_leaves_it() {
    support::migrated(run_reinstall_test);
}

async fn run_reinstall_test(url: &str, schema: &str) {
    let db = setup_db(url, schema).await;
    let tmp = hyperidle_domain::temp::TempDir::new().unwrap();
    let (addr, server) = start_server(db.clone(), None, None).await;
    let edit =
        async |input: Value| support::action(addr, "edit_plugin", Some("secret"), input).await;

    let src = tmp.path().join("evolver");
    write_manifest(&src, sample_manifest("evolver", "1.0.0"));
    fs::create_dir_all(src.join("skills/s")).unwrap();
    fs::write(src.join("skills/s/SKILL.md"), "v1 body").unwrap();

    let (status, body) = edit(json!({
        "source": {"kind":"folder","path":src,"scope":{"kind":"team","teamId":"t"}}
    }))
    .await;
    assert_eq!(status, 200, "{body:?}");

    // Repeating an answered install needs no source.
    let input = json!({
        "source": {"kind":"folder","path":src,"scope":{"kind":"team","teamId":"t"}}
    })
    .to_string();
    let keyed = async || {
        let headers = [
            ("Content-Type", "application/json"),
            ("X-API-Key", "secret"),
            ("X-HyperIdle-Write", "00000000-0000-4000-8000-000000000001"),
        ];
        support::raw_path(addr, "POST", "/api/actions/edit_plugin", &headers, &input).await
    };
    let first = keyed().await;
    assert_eq!(first.0, 200, "{first:?}");
    let away = tmp.path().join("away");
    fs::rename(&src, &away).unwrap();
    let mut again = keyed().await;
    // Only whether the source is still there is read afresh.
    assert_eq!(again.1["data"]["source"]["found"], false);
    again.1["data"]["source"]["found"] = true.into();
    assert_eq!(again, first);
    fs::rename(&away, &src).unwrap();

    // Reinstall v2.0.0 replaces what the install keeps.
    write_manifest(&src, sample_manifest("evolver", "2.0.0"));
    fs::write(src.join("skills/s/SKILL.md"), "v2 body").unwrap();
    let (status, body) = edit(json!({
        "source": {"kind":"folder","path":src,"scope":{"kind":"team","teamId":"t"}}
    }))
    .await;
    assert_eq!(status, 200, "{body:?}");
    assert_eq!(body["data"]["version"], "2.0.0");
    let kept = async || -> String {
        db.read()
            .await
            .query_one("SELECT manifest FROM plugins WHERE id='evolver@t'", &[])
            .await
            .unwrap()
            .get(0)
    };
    let second = kept().await;
    assert!(second.contains("v2 body"));

    // A refused source leaves it as it was.
    write_manifest(&src, json!({"$schema": SCHEMA}));
    fs::write(src.join("skills/s/SKILL.md"), "v3 body").unwrap();
    let (status, body) = edit(json!({
        "source": {"kind":"folder","path":src,"scope":{"kind":"team","teamId":"t"}}
    }))
    .await;
    assert_eq!(status, 422, "{body:?}");
    assert_eq!(body["problems"][0]["code"], "install_failed");
    assert_eq!(kept().await, second);

    server.abort();
}
