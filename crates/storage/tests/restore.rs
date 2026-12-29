#![cfg(unix)]
use hyperidle_storage::{
    Store,
    cluster::{Cluster, Mode},
    keys::persist_agent_runner_key,
    migrate,
    reports::{delete_pending_report, load_pending_reports, persist_pending_report},
};
use std::{
    path::{Path, PathBuf},
    process::{Command, Output},
};

const DBS: [&str; 2] = ["workspace", "runner"];
const NOW: &str = "2026-01-02T03:04:05.678Z";

fn migrations(cluster: &Cluster) -> [usize; 2] {
    let framework = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../framework");
    [
        ("db", Store::LocalWorkspace, cluster.workspace().unwrap()),
        ("runner-db", Store::Runner, cluster.runner().unwrap()),
    ]
    .map(|(folder, store, mut db)| {
        migrate(&mut db, store, &framework.join(folder).join("drizzle")).unwrap()
    })
}

fn pg(bin: &Path, cluster: &Cluster, tool: &str, db: &str, args: &[&str], file: &Path) -> Output {
    Command::new(bin.join(tool))
        .env_clear()
        .arg("-h")
        .arg(cluster.socket_dir())
        .args(["-U", "hyperidle", "-p", "5432", "-w", "-d", db])
        .args(args)
        .arg(file)
        .output()
        .unwrap()
}

fn restore(bin: &Path, cluster: &Cluster, db: &str, file: &Path) -> Output {
    let args = ["--single-transaction", "--exit-on-error"];
    pg(bin, cluster, "pg_restore", db, &args, file)
}

fn assert_ok(output: Output) {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Whole schema, rows and sequences of both stores, then the search vector a dump leaves out.
fn snapshot(bin: &Path, cluster: &Cluster, tmp: &Path) -> [String; 3] {
    let [workspace, runner] = DBS.map(|db| {
        let file = tmp.join("snapshot.sql");
        // A fixed key keeps two dumps of equal stores byte-identical.
        let args = ["--restrict-key=snapshot", "-f"];
        assert_ok(pg(bin, cluster, "pg_dump", db, &args, &file));
        std::fs::read_to_string(file).unwrap()
    });
    let search = cluster
        .workspace()
        .unwrap()
        .query_one(
            "SELECT id || ' ' || fts_vector::text FROM documents
             WHERE fts_vector @@ plainto_tsquery('english', 'launch')",
            &[],
        )
        .unwrap()
        .get(0);
    [workspace, runner, search]
}

fn assert_same(actual: &[String; 3], expected: &[String; 3]) {
    for (actual, expected) in actual.iter().zip(expected) {
        for (actual, expected) in actual.lines().zip(expected.lines()) {
            assert_eq!(actual, expected);
        }
        assert_eq!(actual.len(), expected.len());
    }
}

#[test]
#[ignore = "requires packaged PostgreSQL 18 binaries"]
fn backup_restores_pending_delivery_and_search() {
    let bin = PathBuf::from(std::env::var_os("HI_POSTGRES_BIN").unwrap());
    let tmp = hyperidle_domain::temp::TempDir::new().unwrap();
    let tmp = tmp.path();
    let source = Cluster::start(&bin, &tmp.join("original"), Mode::Local).unwrap();
    assert!(migrations(&source).iter().all(|&n| n > 0));
    source
        .workspace()
        .unwrap()
        .batch_execute(
            "INSERT INTO users(id,name,kind,role,status,created_at,key_hash)
             VALUES ('me','Maya','human','founder','active','2025',encode(sha256('fixture'),'hex'));
             INSERT INTO documents(id,scope_kind,scope_id,title,body,format,status,slot,updated_by,created_at,updated_at)
             VALUES ('note','user','me','Plan','😀 launch 2–5','markdown','active','ordinary','me','2025','2025');
             SELECT setval(pg_get_serial_sequence('pending_workflow_events','sequence'),7000000000,true);",
        )
        .unwrap();
    let mut db = source.runner().unwrap();
    persist_agent_runner_key(&mut db, "bot", "fixture-key", NOW).unwrap();
    for payload in ["{ \"event\": 2 }", "{\"event\":1}", "{}"] {
        persist_pending_report(&mut db, "session", "bot", payload, NOW).unwrap();
    }
    delete_pending_report(&mut db, 3).unwrap();
    let reports = load_pending_reports(&mut db).unwrap();
    assert_eq!(reports.len(), 2);
    drop(db);
    let expected = snapshot(&bin, &source, tmp);
    for db in DBS {
        let args = ["-Fc", "-Z0", "-f"];
        assert_ok(pg(&bin, &source, "pg_dump", db, &args, &tmp.join(db)));
    }

    // The source stays live, so a restore that reached the wrong server would show.
    let profile = tmp.join("restored copy");
    let restored = Cluster::start(&bin, &profile, Mode::Local).unwrap();
    for db in DBS {
        // Losing the last byte fails after the schema and rows were sent. The good restore
        // that follows only succeeds if all of that was rolled back.
        let archive = std::fs::read(tmp.join(db)).unwrap();
        let broken = tmp.join("broken");
        std::fs::write(&broken, &archive[..archive.len() - 1]).unwrap();
        let failed = restore(&bin, &restored, db, &broken);
        assert!(!failed.status.success());
        let error = String::from_utf8_lossy(&failed.stderr);
        assert!(error.contains("end of file"), "{error}");
        assert_same(&snapshot(&bin, &source, tmp), &expected);

        assert_ok(restore(&bin, &restored, db, &tmp.join(db)));
    }
    restored.stop().unwrap();

    let restored = Cluster::start(&bin, &profile, Mode::Local).unwrap();
    assert_same(&snapshot(&bin, &restored, tmp), &expected);
    assert_eq!(migrations(&restored), [0, 0]);
    let mut db = restored.runner().unwrap();
    assert_eq!(load_pending_reports(&mut db).unwrap(), reports);
    persist_pending_report(&mut db, "session", "bot", "{}", NOW).unwrap();
    assert_eq!(load_pending_reports(&mut db).unwrap()[2].sequence, 4);
    let next: i64 = restored
        .workspace()
        .unwrap()
        .query_one(
            "SELECT nextval(pg_get_serial_sequence('pending_workflow_events','sequence'))",
            &[],
        )
        .unwrap()
        .get(0);
    assert_eq!(next, 7_000_000_001);
    drop(db);
    restored.stop().unwrap();
    assert_same(&snapshot(&bin, &source, tmp), &expected);
    source.stop().unwrap();
}
