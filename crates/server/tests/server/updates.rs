//! Server copies replaced one by one, while the database gets the new copy's migrations.
use crate::startup::{Server, command, get, refused, signal, start};
use hyperidle_domain::temp::TempDir;
use hyperidle_pg::blocking::Client;
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Output, Stdio},
    time::{Duration, Instant},
};

fn shipped() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../framework/db/drizzle")
}

/// The shipped migrations without the last `without`, then these: SQL, and whether it only adds.
fn folder(without: usize, more: &[(&str, bool)]) -> TempDir {
    let folder = TempDir::new().unwrap();
    fs::create_dir(folder.path().join("meta")).unwrap();
    let text = fs::read(shipped().join("meta/_journal.json")).unwrap();
    let mut journal: Value = serde_json::from_slice(&text).unwrap();
    let entries = journal["entries"].as_array_mut().unwrap();
    entries.truncate(entries.len() - without);
    for entry in entries.iter() {
        let file = format!("{}.sql", entry["tag"].as_str().unwrap());
        fs::copy(shipped().join(&file), folder.path().join(&file)).unwrap();
    }
    // The lock test needs an unmarked last migration even if the next release only adds.
    if without == 0 && more.is_empty() {
        entries.last_mut().unwrap()["adds"] = false.into();
    }
    for (n, (sql, adds)) in more.iter().enumerate() {
        let when = entries.last().unwrap()["when"].as_i64().unwrap() + 1;
        let tag = format!("later_{n}");
        fs::write(folder.path().join(format!("{tag}.sql")), sql).unwrap();
        let mut entry = json!({"when": when, "tag": tag});
        if *adds {
            entry["adds"] = true.into();
        }
        entries.push(entry);
    }
    fs::write(
        folder.path().join("meta/_journal.json"),
        journal.to_string(),
    )
    .unwrap();
    folder
}

fn migrate(database: &str, schema: &[&str], folder: &Path) -> Output {
    command(database)
        .arg("--migrate-shared")
        .args(schema)
        .arg(folder)
        .output()
        .unwrap()
}

fn migrated(out: Output) -> String {
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{said}");
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

fn failed(out: Output) -> String {
    assert!(!out.status.success());
    String::from_utf8(out.stderr).unwrap()
}

/// A database of its own, its address, and a connection to look into it.
fn database(name: &str, exercise: impl FnOnce(&str, &mut Client)) {
    let url = std::env::var("HYPERIDLE_TEST_PG").unwrap();
    let name = format!("server_{name}_{}", std::process::id());
    let mut admin = Client::connect(&url).unwrap();
    admin
        .batch_execute(&format!("CREATE DATABASE {name}"))
        .unwrap();
    let own = format!("{url} dbname={name}");
    exercise(&own, &mut Client::connect(&own).unwrap());
    admin
        .batch_execute(&format!("DROP DATABASE {name} WITH (FORCE)"))
        .unwrap();
}

fn answers(server: &Server) {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (status, health) = runtime.block_on(get(server.local(), "/api/health"));
    assert_eq!((status, &health["status"]), (200, &json!("ok")));
}

fn stop(mut server: Server) {
    signal(&server.child, "-TERM");
    assert!(server.child.wait().unwrap().success());
}

fn count(db: &mut Client, sql: &str) -> i64 {
    db.query_one(sql, &[]).unwrap().get(0)
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn only_a_migration_that_adds_runs_beside_a_server() {
    database("adds", |url, db| {
        let serve = || start(command(url).arg("--loopback"));
        assert_ne!(migrated(migrate(url, &[], &shipped())), "0");
        let old = serve();

        let adds = ("CREATE TABLE extra(id int)", true);
        let marked = folder(0, &[adds]);
        assert_eq!(migrated(migrate(url, &[], marked.path())), "1");
        answers(&old);
        // The older copy starts again, and its image has nothing to do.
        stop(serve());
        assert_eq!(migrated(migrate(url, &[], &shipped())), "0");

        let history = "SELECT count(*) FROM __drizzle_migrations";
        let before = count(db, history);
        let renames = ("ALTER TABLE extra RENAME TO renamed", false);
        let unmarked = folder(0, &[adds, renames]);
        let said = failed(migrate(url, &[], unmarked.path()));
        assert!(
            said.contains("servers of this workspace still run; stop them first"),
            "{said}"
        );
        assert_eq!(count(db, history), before);
        let extra = "SELECT count(*) FROM pg_tables WHERE tablename='extra'";
        assert_eq!(count(db, extra), 1);
        answers(&old);

        stop(old);
        assert_eq!(migrated(migrate(url, &[], unmarked.path())), "1");
        let said = refused(command(url).arg("--loopback"));
        assert!(
            said.contains("Workspace database is newer than this server"),
            "{said}"
        );
        let said = failed(migrate(url, &[], &shipped()));
        assert!(said.contains("database is newer"), "{said}");
    });
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn a_history_from_before_the_mark_goes_on() {
    database("unmarked", |url, db| {
        let serve = || start(command(url).arg("--loopback"));
        migrated(migrate(url, &[], &shipped()));
        db.batch_execute("ALTER TABLE __drizzle_migrations DROP COLUMN adds")
            .unwrap();
        stop(serve());
        assert_eq!(migrated(migrate(url, &[], &shipped())), "0");
        let adds = folder(0, &[("CREATE TABLE extra(id int)", true)]);
        assert_eq!(migrated(migrate(url, &[], adds.path())), "1");
        stop(serve());
    });
}

/// Hold the history table open so the upgrade waits after taking the server lock.
#[test]
#[ignore = "requires disposable PostgreSQL"]
fn a_server_waits_for_a_migration_under_way() {
    database("waits", |url, db| {
        migrated(migrate(url, &[], folder(1, &[]).path()));
        db.batch_execute("ALTER TABLE __drizzle_migrations DROP COLUMN adds")
            .unwrap();
        db.batch_execute(
            "BEGIN;
             SELECT pg_advisory_xact_lock_shared(104728,hashtext(current_schema()))",
        )
        .unwrap();
        let mut blocker = Client::connect(url).unwrap();
        blocker
            .batch_execute("BEGIN; LOCK TABLE __drizzle_migrations IN ACCESS SHARE MODE")
            .unwrap();
        let mut watch = Client::connect(url).unwrap();
        let mut queued = |held: bool, count_of: i64| {
            let sql = format!(
                "SELECT count(*) FROM pg_locks l JOIN pg_database d ON d.oid=l.database AND d.datname=current_database()
                 WHERE locktype='advisory' AND classid=104728 AND granted={held}"
            );
            let deadline = Instant::now() + Duration::from_secs(10);
            while count(&mut watch, &sql) != count_of {
                assert!(Instant::now() < deadline, "no lock with granted={held}");
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        let next = folder(0, &[]);
        let mut migrator = command(url)
            .arg("--migrate-shared")
            .arg(next.path())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        queued(false, 1);
        // A server between taking its lock and checking the old history must still finish.
        db.batch_execute("SET LOCAL lock_timeout='1s'; SELECT * FROM __drizzle_migrations")
            .unwrap();
        db.batch_execute("COMMIT").unwrap();
        queued(true, 1);
        let mut server = command(url)
            .arg("--loopback")
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        queued(false, 1);
        blocker.batch_execute("COMMIT").unwrap();
        assert!(migrator.wait().unwrap().success());
        let mut line = String::new();
        BufReader::new(server.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let addr = line.trim().parse().expect("it started");
        stop(Server {
            child: server,
            addr,
        });
    });
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn workspaces_in_one_database_do_not_hold_each_other_up() {
    database("two", |url, db| {
        db.batch_execute("CREATE SCHEMA one; CREATE SCHEMA two")
            .unwrap();
        migrated(migrate(url, &["one"], &shipped()));
        migrated(migrate(url, &["two"], folder(1, &[]).path()));
        let mut cmd = command(url);
        cmd.args(["--shared-schema", "one", "--loopback"])
            .env("HYPERIDLE_SIGN_IN_ISSUER", "https://id.example.com")
            .env("HYPERIDLE_SIGN_IN_CLIENT_ID", "desktop");
        let server = start(&mut cmd);
        assert_eq!(migrated(migrate(url, &["two"], &shipped())), "1");
        stop(server);
    });
}
