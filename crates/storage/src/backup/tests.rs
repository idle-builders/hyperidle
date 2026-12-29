use super::*;
use crate::cluster::{Cluster, Mode};
use postgres::Client;
use std::{
    cell::{Cell, RefCell},
    os::unix::fs::PermissionsExt,
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicI32, Ordering},
    },
    time::Instant,
};

fn at(stamp: &str) -> SystemTime {
    dates::parse_rfc3339(stamp).unwrap().0
}

fn minutes_of(count: u64) -> Duration {
    Duration::from_secs(count * 60)
}

/// A folder named like a finished copy, or an unfinished one.
fn make_at(data: &Path, when: &str, hidden: &str) -> PathBuf {
    let name = format!("{hidden}{}{}-aaaaaa", prefix(data), stamp(at(when)));
    let path = data.parent().unwrap().join(name);
    fs::create_dir(&path).unwrap();
    path
}

fn database() -> (hyperidle_domain::temp::TempDir, PathBuf) {
    let temp = hyperidle_domain::temp::TempDir::new().unwrap();
    let data = temp.path().join("postgres");
    fs::create_dir(&data).unwrap();
    (temp, data)
}

#[test]
fn a_name_holds_the_moment_and_reads_back() {
    let moment = at("2026-01-05T04:07:09.012Z");
    assert_eq!(stamp(moment), "20260105T040709012");
    let (_temp, data) = database();
    let made = make_at(&data, "2026-01-05T04:07:09.012Z", "");
    assert_eq!(made_at(&data, &made), Some(moment));
}

#[test]
fn lists_finished_copies_oldest_first_and_nothing_else() {
    let (temp, data) = database();
    assert!(list(&data, "").is_empty());
    let second = make_at(&data, "2026-01-05T02:00:00Z", "");
    let first = make_at(&data, "2026-01-05T01:00:00Z", "");
    make_at(&data, "2026-01-05T03:00:00Z", ".");
    for other in [
        "postgres-backup-notes",
        "postgres-backup-20260105T030000000-aaaaa",
        "other-backup-20260105T030000000-aaaaaa",
        "postgres-before-restore",
    ] {
        fs::create_dir(temp.path().join(other)).unwrap();
    }
    fs::write(
        temp.path()
            .join("postgres-backup-20260105T040000000-aaaaaa"),
        "",
    )
    .unwrap();
    std::os::unix::fs::symlink(
        &first,
        temp.path()
            .join("postgres-backup-20260105T050000000-aaaaaa"),
    )
    .unwrap();
    assert_eq!(list(&data, ""), [first, second]);
}

#[test]
fn keeps_the_latest_three_and_the_newest_on_each_of_seven_utc_dates() {
    let (_temp, data) = database();
    let gone = make_at(&data, "2025-12-29T23:59:59.999Z", "");
    let oldest_daily = make_at(&data, "2025-12-30T00:00:00Z", "");
    make_at(&data, "2026-01-04T01:00:00Z", "");
    let yesterday = make_at(&data, "2026-01-04T23:59:59.999Z", "");
    make_at(&data, "2026-01-05T00:00:00Z", "");
    let newest = [1, 2, 3].map(|hour| make_at(&data, &format!("2026-01-05T0{hour}:00:00Z"), ""));

    prune(&data, at("2026-01-05T04:00:00Z")).unwrap();

    let mut kept = vec![oldest_daily, yesterday];
    kept.extend(newest);
    assert_eq!(list(&data, ""), kept);
    assert!(!gone.exists());
}

#[test]
fn keeps_only_the_latest_three_when_all_are_ahead_of_the_clock() {
    let (_temp, data) = database();
    make_at(&data, "2026-01-06T00:00:00Z", "");
    let newest = [7, 8, 9].map(|day| make_at(&data, &format!("2026-01-0{day}T00:00:00Z"), ""));
    prune(&data, at("2026-01-05T23:59:59.999Z")).unwrap();
    assert_eq!(list(&data, ""), newest);
}

#[test]
fn removes_unfinished_copies_only() {
    let (temp, data) = database();
    let finished = make_at(&data, "2026-01-05T01:00:00Z", "");
    let unfinished = make_at(&data, "2026-01-05T02:00:00Z", ".");
    fs::create_dir(unfinished.join("data")).unwrap();
    let unrelated = temp.path().join(".postgres-backup-notes");
    fs::create_dir(&unrelated).unwrap();

    remove_unfinished(&data).unwrap();

    assert!(!unfinished.exists());
    assert!(unrelated.is_dir());
    assert_eq!(list(&data, ""), [finished]);
}

/// Runs the schedule on a clock of its own for `waits` waits. Returns when each copy was
/// tried, in minutes after the start, and the waits in minutes.
fn schedule(waits: usize, newest: Option<i64>, fail_first: bool) -> (Vec<u64>, Vec<u64>) {
    let start = at("2026-01-05T00:00:00Z");
    let clock = Cell::new(start);
    let newest = Cell::new(newest.map(|minutes| {
        let span = minutes_of(minutes.unsigned_abs());
        if minutes < 0 {
            start - span
        } else {
            start + span
        }
    }));
    let minutes =
        |clock: &Cell<SystemTime>| clock.get().duration_since(start).unwrap().as_secs() / 60;
    let (tried, waited) = (RefCell::new(vec![]), RefCell::new(vec![]));
    every_hour(
        || clock.get(),
        |wait| {
            clock.set(clock.get() + wait);
            waited.borrow_mut().push(wait.as_secs() / 60);
            waited.borrow().len() <= waits
        },
        || newest.get(),
        || {
            tried.borrow_mut().push(minutes(&clock));
            if fail_first && tried.borrow().len() == 1 {
                return Err("disk full".into());
            }
            newest.set(Some(clock.get()));
            Ok(())
        },
        |error| assert_eq!(error.to_string(), "disk full"),
    );
    (tried.into_inner(), waited.into_inner())
}

#[test]
fn backs_up_at_start_and_then_every_hour() {
    assert_eq!(schedule(3, None, false).0, [0, 60, 120]);
}

#[test]
fn waits_only_what_is_left_after_a_restart() {
    let (tried, waited) = schedule(2, Some(-30), false);
    assert_eq!((tried, &waited[..2]), (vec![30], &[0, 30][..]));
}

#[test]
fn never_waits_more_than_an_hour() {
    // A copy dated ahead of the clock, as after the clock was set back.
    let (tried, waited) = schedule(5, Some(150), false);
    assert_eq!(tried, [210]);
    assert_eq!(waited[..4], [0, 60, 60, 60]);
}

#[test]
fn tries_again_an_hour_after_a_failure() {
    assert_eq!(schedule(2, None, true).0, [0, 60]);
}

#[test]
fn clock_set_back_after_failure_still_retries_in_one_hour() {
    let start = at("2026-01-05T10:00:00Z");
    let clock = Cell::new(start);
    let tried = RefCell::new(vec![]);
    let mut waits = 0usize;
    every_hour(
        || clock.get(),
        |wait| {
            waits += 1;
            if waits == 2 {
                // Clock jumped back 5 hours during the 1-hour wait after failure.
                clock.set(clock.get() - minutes_of(300) + wait);
            } else {
                clock.set(clock.get() + wait);
            }
            waits <= 2
        },
        || None,
        || {
            tried.borrow_mut().push(clock.get());
            Err("disk full".into())
        },
        |_| {},
    );
    assert_eq!(tried.into_inner(), [start, start - minutes_of(240)]);
}

#[test]
fn sleep_until_wakes_when_wall_clock_advances_during_sleep() {
    let (_tx, rx) = mpsc::channel::<()>();
    let calls = Cell::new(0);
    let start = at("2026-01-05T00:00:00Z");
    let started = Instant::now();
    let ok = sleep_until(
        &rx,
        Duration::from_secs(5),
        Duration::from_millis(10),
        || {
            let n = calls.get();
            calls.set(n + 1);
            if n == 0 {
                start
            } else {
                // Simulates waking from multi-hour Mac sleep after one short slice.
                start + minutes_of(180)
            }
        },
    );
    assert!(ok);
    assert!(
        started.elapsed() < Duration::from_millis(500),
        "did not wake early on wall-clock jump: {:?}",
        started.elapsed()
    );
}

#[test]
fn copy_data_excludes_transient_files_and_makes_pg_wal_subdirs() {
    let temp = hyperidle_domain::temp::TempDir::new().unwrap();
    let src = temp.path().join("src");
    let dst = temp.path().join("dst");
    fs::create_dir_all(src.join("global")).unwrap();
    fs::create_dir_all(src.join("base/1")).unwrap();
    fs::create_dir_all(src.join("pg_wal")).unwrap();
    fs::create_dir_all(src.join("pg_stat_tmp")).unwrap();
    for keep in ["PG_VERSION", "base/1/1259", "global/pg_filenode.map"] {
        fs::write(src.join(keep), "ok").unwrap();
    }
    for skip in [
        "postmaster.pid",
        "postmaster.opts",
        "postgresql.auto.conf.tmp",
        "current_logfiles.tmp",
        "backup_label",
        "tablespace_map",
        "backup_manifest",
        ".DS_Store",
        "global/pg_control",
        "base/1/pg_internal.init",
        "base/1/pg_internal.init.42",
        "base/1/pgsql_tmp99",
        "base/1/.DS_Store",
        "pg_wal/000000010000000000000001",
        "pg_stat_tmp/stats.stat",
    ] {
        fs::write(src.join(skip), "skip").unwrap();
    }
    let cancel = AtomicBool::new(false);
    copy_data(&src, &src, &dst, true, &cancel, &mut |_| {}).unwrap();
    for keep in [
        "PG_VERSION",
        "base/1/1259",
        "global/pg_filenode.map",
        "pg_wal/archive_status",
        "pg_wal/summaries",
        "pg_stat_tmp",
    ] {
        assert!(dst.join(keep).exists(), "missing {keep}");
    }
    for skip in [
        "postmaster.pid",
        "postmaster.opts",
        "postgresql.auto.conf.tmp",
        "current_logfiles.tmp",
        "backup_label",
        "tablespace_map",
        "backup_manifest",
        ".DS_Store",
        "global/pg_control",
        "base/1/pg_internal.init",
        "base/1/pg_internal.init.42",
        "base/1/pgsql_tmp99",
        "base/1/.DS_Store",
        "pg_wal/000000010000000000000001",
        "pg_stat_tmp/stats.stat",
    ] {
        assert!(!dst.join(skip).exists(), "should exclude {skip}");
    }
}

// The rest need PostgreSQL 18: HI_POSTGRES_BIN, `cargo test -p hyperidle-storage -- --ignored`.

fn pg_bin() -> PathBuf {
    PathBuf::from(std::env::var_os("HI_POSTGRES_BIN").expect("HI_POSTGRES_BIN must be set"))
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(started.elapsed() < Duration::from_secs(30), "{what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn count(db: &mut Client, query: &str) -> i64 {
    db.query_one(query, &[]).unwrap().get(0)
}

/// Commits one row after another, and now and then makes and drops a table, until told.
struct Writer {
    newest: Arc<AtomicI32>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Writer {
    fn start(mut db: Client) -> Self {
        db.batch_execute(
            "CREATE TABLE IF NOT EXISTS rows (id serial PRIMARY KEY, filler text NOT NULL)",
        )
        .unwrap();
        let newest = Arc::new(AtomicI32::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let (said, stopped) = (newest.clone(), stop.clone());
        let thread = std::thread::spawn(move || {
            while !stopped.load(Ordering::Relaxed) {
                // The database may be killed under it.
                let Ok(row) = db.query_one(
                    "INSERT INTO rows (filler) VALUES (repeat('x', 500)) RETURNING id",
                    &[],
                ) else {
                    return;
                };
                let id: i32 = row.get(0);
                said.store(id, Ordering::SeqCst);
                if id % 50 == 0 {
                    let _ = db.batch_execute(
                        "CREATE TABLE passing AS SELECT * FROM rows; DROP TABLE passing",
                    );
                }
            }
        });
        Self {
            newest,
            stop,
            thread: Some(thread),
        }
    }

    fn committed(&self) -> i32 {
        self.newest.load(Ordering::SeqCst)
    }

    fn more(&self, rows: i32) {
        let goal = self.committed() + rows;
        until("writes went on", || self.committed() >= goal);
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = self.thread.take().map(std::thread::JoinHandle::join);
    }
}

/// The restore of the user guide: rename the database folder away, put a copy of the backup in
/// its place, start. Then everything up to `committed` is there and every table reads.
fn restore(profile: &Path, backup: &Path, committed: i32) {
    static NEXT_BEFORE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let data = profile.join("postgres");
    let before = profile.join(format!(
        "postgres-before-restore-{}",
        NEXT_BEFORE.fetch_add(1, Ordering::Relaxed)
    ));
    fs::rename(&data, before).unwrap();
    let copied = Command::new("cp")
        .arg("-Rp")
        .arg(backup)
        .arg(&data)
        .status();
    assert!(copied.unwrap().success());
    let cluster = Cluster::start(&pg_bin(), profile, Mode::Local).unwrap();
    let mut db = cluster.workspace().unwrap();
    let there = format!("SELECT count(*) FROM rows WHERE id <= {committed}");
    db.batch_execute(
        "SET enable_indexscan=off; SET enable_indexonlyscan=off; SET enable_bitmapscan=off",
    )
    .unwrap();
    assert_eq!(count(&mut db, &there), i64::from(committed));
    let all = count(&mut db, "SELECT count(*) FROM rows");
    db.batch_execute("RESET ALL; SET enable_seqscan=off")
        .unwrap();
    assert_eq!(count(&mut db, &there), i64::from(committed));
    assert_eq!(
        count(&mut db, "SELECT count(*) FROM rows WHERE id > 0"),
        all
    );
    // Every table and index of every database can be read in full.
    for mut db in [db, cluster.runner().unwrap()] {
        let tables = db
            .query(
                "SELECT oid::regclass::text FROM pg_class WHERE relkind IN ('r','t','m')",
                &[],
            )
            .unwrap();
        for table in &tables {
            let name: String = table.get(0);
            db.query(&format!("SELECT count(*) FROM {name}"), &[])
                .unwrap();
        }
        db.batch_execute("CREATE TABLE IF NOT EXISTS written_after_restore AS SELECT 1 AS one")
            .unwrap();
    }
    assert_eq!(
        count(&mut cluster.runner().unwrap(), "SELECT count(*) FROM kept"),
        1
    );
    cluster.stop().unwrap();
}

fn start_with_data(profile: &Path) -> Cluster {
    let cluster = Cluster::start(&pg_bin(), profile, Mode::Local).unwrap();
    cluster
        .runner()
        .unwrap()
        .batch_execute("CREATE TABLE IF NOT EXISTS kept AS SELECT 'runner' AS store")
        .unwrap();
    cluster
}

#[test]
#[ignore = "requires PostgreSQL 18 binaries"]
fn a_copy_taken_while_rows_are_written_restores() {
    let temp = hyperidle_domain::temp::TempDir::new().unwrap();
    let profile = temp.path().join("profile");
    let cluster = start_with_data(&profile);
    let data = profile.join("postgres");
    let writer = Writer::start(cluster.workspace().unwrap());
    writer.more(2000);

    let committed = writer.committed();
    let mut files = 0;
    let cancel = AtomicBool::new(false);
    let backup = back_up(&cluster.config, &data, &cancel, &mut |_| {
        // Writers go on while the copy is half made.
        files += 1;
        if files % 200 == 0 {
            writer.more(100);
        }
    })
    .unwrap();
    assert!(files > 400, "{files}");
    assert!(writer.committed() > committed);
    drop(writer);

    assert_eq!(list(&data, ""), [backup.clone()]);
    assert!(list(&data, ".").is_empty());
    assert_eq!(
        fs::metadata(&backup).unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert!(!backup.join("postmaster.pid").exists());
    assert!(backup.join("pg_wal/archive_status").is_dir());
    assert!(backup.join("pg_wal/summaries").is_dir());
    assert!(data.join("PG_VERSION").is_file(), "the original stays");
    // Explicitly dropped before returning.
    let mut db = cluster.runner().unwrap();
    until("slot gone", || {
        count(&mut db, "SELECT count(*) FROM pg_replication_slots") == 0
    });
    cluster.stop().unwrap();
    restore(&profile, &backup, committed);
}

#[test]
#[ignore = "requires PostgreSQL 18 binaries"]
fn a_linked_database_folder_restores_what_was_committed() {
    let temp = hyperidle_domain::temp::TempDir::new().unwrap();
    let profile = temp.path().join("profile");
    start_with_data(&profile).stop().unwrap();
    let real = temp.path().join("real-db");
    fs::rename(profile.join("postgres"), &real).unwrap();
    std::os::unix::fs::symlink(&real, profile.join("postgres")).unwrap();
    let cluster = start_with_data(&profile);
    let writer = Writer::start(cluster.workspace().unwrap());
    writer.more(1);
    drop(writer);
    let mut db = cluster.workspace().unwrap();
    let committed = count(&mut db, "SELECT max(id)::int8 FROM rows") as i32;
    let backup = back_up(
        &cluster.config,
        &profile.join("postgres"),
        &AtomicBool::new(false),
        &mut |_| {},
    )
    .unwrap();
    db.batch_execute("INSERT INTO rows (filler) VALUES ('after')")
        .unwrap();
    drop(db);
    cluster.stop().unwrap();
    assert!(!backup.is_symlink());
    restore(&profile, &backup, committed);
    let cluster = Cluster::start(&pg_bin(), &profile, Mode::Local).unwrap();
    let rows = count(
        &mut cluster.workspace().unwrap(),
        "SELECT count(*) FROM rows",
    );
    assert_eq!(rows, i64::from(committed), "nothing from after the copy");
}

#[test]
#[ignore = "requires PostgreSQL 18 binaries"]
fn a_killed_database_leaves_no_copy_and_the_next_one_works() {
    let temp = hyperidle_domain::temp::TempDir::new().unwrap();
    let profile = temp.path().join("profile");
    let mut cluster = start_with_data(&profile);
    let data = profile.join("postgres");
    let writer = Writer::start(cluster.workspace().unwrap());
    writer.more(100);
    let earlier = back_up(&cluster.config, &data, &AtomicBool::new(false), &mut |_| {}).unwrap();
    let committed_then = writer.committed();

    let pid: libc::pid_t = fs::read_to_string(data.join("postmaster.pid"))
        .unwrap()
        .lines()
        .next()
        .unwrap()
        .parse()
        .unwrap();
    let mut files = 0;
    let failed = back_up(&cluster.config, &data, &AtomicBool::new(false), &mut |_| {
        files += 1;
        if files == 100 {
            // SAFETY: the postmaster this test started.
            assert_eq!(unsafe { libc::kill(pid, libc::SIGKILL) }, 0);
        }
    });
    assert!(failed.is_err());
    assert_eq!(list(&data, ""), [earlier.clone()]);
    assert!(list(&data, ".").is_empty());
    let committed = writer.committed();
    drop(writer);
    until("database gone", || cluster.exited().unwrap());
    drop(cluster);
    // Its helpers leave a moment after it.
    std::thread::sleep(Duration::from_secs(1));

    // What a killed host would have left behind.
    let unfinished = make_at(&data, "2026-01-05T02:00:00Z", ".");
    fs::write(unfinished.join("half"), "partial").unwrap();
    fs::remove_dir_all(&earlier).unwrap();
    let cluster = start_with_data(&profile);
    let failures = Arc::new(std::sync::Mutex::new(vec![]));
    let said = failures.clone();
    let backups = cluster
        .backups(move |error| said.lock().unwrap().push(error))
        .unwrap();
    until("a copy", || !list(&data, "").is_empty());
    drop(backups);
    assert_eq!(*failures.lock().unwrap(), Vec::<String>::new());
    assert!(!unfinished.exists());
    let backup = list(&data, "").pop().unwrap();
    cluster.stop().unwrap();
    assert!(committed >= committed_then);
    restore(&profile, &backup, committed);
}

#[test]
#[ignore = "requires PostgreSQL 18 binaries"]
fn stopping_cancels_running_copy_cleanly_and_shared_makes_none() {
    let temp = hyperidle_domain::temp::TempDir::new().unwrap();
    let shared = Cluster::start(&pg_bin(), &temp.path().join("shared"), Mode::Joined).unwrap();
    assert!(shared.backups(|_| {}).is_none());
    shared.stop().unwrap();

    let profile = temp.path().join("local");
    let cluster = start_with_data(&profile);
    let data = profile.join("postgres");
    let cancel = Arc::new(AtomicBool::new(false));
    let stop = cancel.clone();
    let mut files = 0;
    let cancelled = back_up(&cluster.config, &data, &cancel, &mut |_| {
        files += 1;
        if files == 50 {
            stop.store(true, Ordering::Relaxed);
        }
    });
    assert!(
        cancelled
            .as_ref()
            .is_err_and(|e| e.to_string() == "Backup stopped"),
        "{cancelled:?}"
    );
    assert!(list(&data, "").is_empty());
    assert!(list(&data, ".").is_empty());
    let mut db = cluster.runner().unwrap();
    until("slot gone after cancel", || {
        count(&mut db, "SELECT count(*) FROM pg_replication_slots") == 0
    });
    // Backups::drop also stops promptly without reporting an error.
    let backups = cluster.backups(|error| panic!("{error}")).unwrap();
    until("copying", || {
        !list(&data, ".").is_empty() || !list(&data, "").is_empty()
    });
    let stopping = Instant::now();
    drop(backups);
    assert!(stopping.elapsed() < Duration::from_secs(5));
    assert!(list(&data, ".").is_empty());
    cluster.stop().unwrap();
}

#[test]
#[ignore = "requires PostgreSQL 18 binaries"]
fn concurrent_backups_and_terminated_backend_leave_no_slots() {
    let temp = hyperidle_domain::temp::TempDir::new().unwrap();
    let profile = temp.path().join("profile");
    let cluster = start_with_data(&profile);
    let data = profile.join("postgres");
    let writer = Writer::start(cluster.workspace().unwrap());
    writer.more(50);
    drop(writer);
    let committed = count(
        &mut cluster.workspace().unwrap(),
        "SELECT count(*) FROM rows",
    ) as i32;

    // Second backup running concurrently with the first succeeds (unique slot names).
    let mut second: Option<PathBuf> = None;
    let cfg = cluster.config.clone();
    let data_clone = data.clone();
    let mut files = 0;
    let first = back_up(&cluster.config, &data, &AtomicBool::new(false), &mut |_| {
        files += 1;
        if files == 100 && second.is_none() {
            second =
                Some(back_up(&cfg, &data_clone, &AtomicBool::new(false), &mut |_| {}).unwrap());
        }
    })
    .unwrap();
    let second = second.expect("second concurrent backup ran");
    assert_ne!(first, second);
    let mut db = cluster.runner().unwrap();
    until("slot gone", || {
        count(&mut db, "SELECT count(*) FROM pg_replication_slots") == 0
    });

    // Terminating the backup's backend mid-copy leaves no partial copy and no slot.
    let mut killer = cluster.workspace().unwrap();
    let mut seen = 0;
    let killed = back_up(&cluster.config, &data, &AtomicBool::new(false), &mut |_| {
        seen += 1;
        if seen == 50 {
            let _ = killer.batch_execute(
                "SELECT pg_terminate_backend(active_pid) FROM pg_replication_slots WHERE active_pid IS NOT NULL",
            );
        }
    });
    assert!(killed.is_err());
    assert!(list(&data, ".").is_empty());
    until("slot dropped after backend terminate", || {
        count(&mut db, "SELECT count(*) FROM pg_replication_slots") == 0
    });
    cluster.stop().unwrap();

    // Both concurrent backups restore cleanly.
    restore(&profile, &first, committed);
    restore(&profile, &second, committed);
}

#[test]
#[ignore = "requires PostgreSQL 18 binaries"]
fn heavy_writes_twenty_backups_and_restore_then_backup_again() {
    let temp = hyperidle_domain::temp::TempDir::new().unwrap();
    let profile = temp.path().join("profile");
    let cluster = start_with_data(&profile);
    let data = profile.join("postgres");

    let mut setup = cluster.workspace().unwrap();
    setup
        .batch_execute(
            "CREATE TABLE rows (id serial PRIMARY KEY, val int NOT NULL, filler text NOT NULL);
             CREATE INDEX rows_val_idx ON rows (val);",
        )
        .unwrap();
    drop(setup);

    let stop = Arc::new(AtomicBool::new(false));
    let committed = Arc::new(AtomicI32::new(0));
    let (stop_w, comm_w) = (stop.clone(), committed.clone());
    let mut wdb = cluster.workspace().unwrap();
    let mut admin = cluster
        .config
        .clone()
        .dbname("postgres")
        .connect(NoTls)
        .unwrap();
    let writer = std::thread::spawn(move || {
        let mut step = 0i32;
        while !stop_w.load(Ordering::Relaxed) {
            step += 1;
            let Ok(row) = wdb.query_one(
                "INSERT INTO rows (val, filler) VALUES ($1, repeat('z', 2000)) RETURNING id",
                &[&step],
            ) else {
                return;
            };
            let id: i32 = row.get(0);
            comm_w.store(id, Ordering::SeqCst);
            if id % 20 == 0 {
                let _ = wdb.execute("UPDATE rows SET val = val + 1 WHERE id = $1", &[&(id - 5)]);
            }
            if id % 60 == 0 {
                let _ = wdb.batch_execute(
                    "CREATE TABLE churn AS SELECT * FROM rows LIMIT 200; DROP TABLE churn",
                );
                wdb.batch_execute("VACUUM rows").unwrap();
                wdb.batch_execute("CHECKPOINT").unwrap();
            }
            if id % 250 == 0 {
                admin.batch_execute("CREATE DATABASE scratch_bk").unwrap();
                admin.batch_execute("DROP DATABASE scratch_bk").unwrap();
            }
        }
    });

    until("initial rows", || committed.load(Ordering::SeqCst) >= 300);
    let mut taken = Vec::new();
    for i in 0..20 {
        let before = committed.load(Ordering::SeqCst);
        let mut switch = cluster.workspace().unwrap();
        let mut files = 0;
        let bk = back_up(&cluster.config, &data, &AtomicBool::new(false), &mut |_| {
            files += 1;
            // Force multiple WAL segments during the copy on several iterations.
            if i < 4 && (files == 150 || files == 350) {
                let _ = switch.query_one("SELECT pg_switch_wal()", &[]);
            }
        })
        .unwrap();
        taken.push((bk, before));
    }
    stop.store(true, Ordering::Relaxed);
    writer.join().unwrap();
    cluster.stop().unwrap();

    // Verify every one of the 20 backups restores and passes seq vs index scan checks.
    for (bk, before) in &taken {
        restore(&profile, bk, *before);
    }

    // Restore -> use -> back up again -> restore that second-generation backup.
    let (last_bk, last_committed) = taken.last().unwrap();
    let gen2_profile = temp.path().join("gen2");
    fs::create_dir_all(&gen2_profile).unwrap();
    assert!(
        Command::new("cp")
            .args(["-Rp"])
            .arg(last_bk)
            .arg(gen2_profile.join("postgres"))
            .status()
            .unwrap()
            .success()
    );
    let gen2 = Cluster::start(&pg_bin(), &gen2_profile, Mode::Local).unwrap();
    let mut db = gen2.workspace().unwrap();
    let added: i32 = db
        .query_one(
            "INSERT INTO rows (val, filler) VALUES (999999, 'after-restore') RETURNING id",
            &[],
        )
        .unwrap()
        .get(0);
    assert!(added > *last_committed);
    let total_gen2 = count(&mut db, "SELECT count(*) FROM rows");
    drop(db);
    let gen2_bk = back_up(
        &gen2.config,
        &gen2_profile.join("postgres"),
        &AtomicBool::new(false),
        &mut |_| {},
    )
    .unwrap();
    gen2.stop().unwrap();
    // Restore gen2 backup and check both pre-backup rows and the post-restore row (seq vs index scan).
    restore(&gen2_profile, &gen2_bk, *last_committed);
    let check = Cluster::start(&pg_bin(), &gen2_profile, Mode::Local).unwrap();
    let mut db = check.workspace().unwrap();
    assert_eq!(count(&mut db, "SELECT count(*) FROM rows"), total_gen2);
    assert_eq!(
        count(
            &mut db,
            &format!("SELECT count(*) FROM rows WHERE id = {added} AND filler = 'after-restore'")
        ),
        1
    );
    check.stop().unwrap();
}
