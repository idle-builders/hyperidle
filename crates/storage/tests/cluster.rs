#![cfg(unix)]
use hyperidle_storage::cluster::{Cluster, Mode};
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

fn pg_bin() -> PathBuf {
    PathBuf::from(std::env::var_os("HI_POSTGRES_BIN").expect("HI_POSTGRES_BIN must be set"))
}

fn write_executable(path: &Path, body: &str) {
    fs::write(path, body).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
#[ignore = "requires PostgreSQL 18 binaries"]
fn local_and_joined_cluster_lifecycle() {
    let bin = pg_bin();
    let tmp = hyperidle_domain::temp::TempDir::new().unwrap();
    // Exceed macOS 104-byte Unix socket path limit to prove sockets stay short under /tmp.
    let profile = tmp
        .path()
        .join("Profile with spaces")
        .join("a".repeat(60))
        .join("b".repeat(60));
    assert!(profile.as_os_str().len() > 120);

    // Joined mode: runner only, private Unix socket, no TCP, exclusive ownership.
    let cluster = Cluster::start(&bin, &profile, Mode::Joined).unwrap();
    let mut db = cluster.runner().unwrap();
    let row = db
        .query_one(
            "SELECT current_setting('server_version_num')::int / 10000,
                current_setting('listen_addresses'), inet_client_addr() IS NULL,
                current_setting('unix_socket_directories'), pg_encoding_to_char(encoding),
                datlocprovider::text, datcollate, datctype, to_tsvector('english', '2–5')::text
           FROM pg_database WHERE datname = current_database()",
            &[],
        )
        .unwrap();
    assert_eq!(row.get::<_, i32>(0), 18);
    assert_eq!(row.get::<_, &str>(1), "");
    assert!(row.get::<_, bool>(2));
    let socket = Path::new(row.get::<_, &str>(3));
    for path in [socket.to_owned(), socket.join(".s.PGSQL.5432")] {
        assert_eq!(fs::metadata(path).unwrap().permissions().mode() & 0o077, 0);
    }
    assert_eq!(row.get::<_, &str>(4), "UTF8");
    assert_eq!(row.get::<_, &str>(5), "c");
    assert_eq!(row.get::<_, &str>(6), "C");
    assert_eq!(row.get::<_, &str>(7), "en_US.UTF-8");
    assert_eq!(row.get::<_, &str>(8), "'2':1 '5':2");

    assert!(cluster.workspace().is_err());
    assert!(
        db.query("SELECT 1 FROM pg_database WHERE datname='workspace'", &[])
            .unwrap()
            .is_empty()
    );

    // Exclusive ownership rejects a second handle without disturbing the active owner.
    assert!(Cluster::start(&bin, &profile, Mode::Local).is_err());
    db.batch_execute("CREATE TABLE marker AS SELECT 7 AS day")
        .unwrap();

    // Fast shutdown disconnects an open client with an uncommitted transaction cleanly.
    db.batch_execute("BEGIN; INSERT INTO marker VALUES (99);")
        .unwrap();
    cluster.stop().unwrap();
    assert!(db.batch_execute("SELECT 1").is_err());
    drop(db);
    assert!(!socket.exists());
    assert!(!profile.join("postgres/postmaster.pid").exists());

    // Restart in Local mode: runner data persists, uncommitted tx rolled back, workspace created.
    let cluster = Cluster::start(&bin, &profile, Mode::Local).unwrap();
    let days: Vec<i32> = cluster
        .runner()
        .unwrap()
        .query("SELECT day FROM marker ORDER BY day", &[])
        .unwrap()
        .into_iter()
        .map(|r| r.get(0))
        .collect();
    assert_eq!(days, vec![7]);
    let mut ws = cluster.workspace().unwrap();
    assert!(ws.query("TABLE marker", &[]).is_err());
    ws.batch_execute("CREATE TABLE ws_marker AS SELECT 42 AS n")
        .unwrap();
    drop(ws);

    // A second independent profile can run concurrently without socket/port/shm conflict.
    let other_profile = tmp.path().join("other-profile");
    let other = Cluster::start(&bin, &other_profile, Mode::Joined).unwrap();
    assert_eq!(
        other
            .runner()
            .unwrap()
            .query_one("SELECT 1", &[])
            .unwrap()
            .get::<_, i32>(0),
        1
    );
    other.stop().unwrap();

    // Drop shuts down cleanly and removes postmaster.pid.
    drop(cluster);
    let data = profile.join("postgres");
    assert!(!data.join("postmaster.pid").exists());

    // Local -> Joined -> Local hides workspace while joined without destroying it.
    let cluster = Cluster::start(&bin, &profile, Mode::Joined).unwrap();
    assert!(cluster.workspace().is_err());
    assert_eq!(
        cluster
            .runner()
            .unwrap()
            .query_one("SELECT day FROM marker", &[])
            .unwrap()
            .get::<_, i32>(0),
        7
    );
    cluster.stop().unwrap();

    let cluster = Cluster::start(&bin, &profile, Mode::Local).unwrap();
    assert_eq!(
        cluster
            .workspace()
            .unwrap()
            .query_one("SELECT n FROM ws_marker", &[])
            .unwrap()
            .get::<_, i32>(0),
        42
    );
    cluster.stop().unwrap();
}

#[test]
#[ignore = "requires PostgreSQL 18 binaries"]
fn failed_startup_cleans_up_child_and_leaves_incompatible_data_untouched() {
    let bin = pg_bin();
    let tmp = hyperidle_domain::temp::TempDir::new().unwrap();
    let profile = tmp.path().join("profile");
    let cluster = Cluster::start(&bin, &profile, Mode::Joined).unwrap();
    cluster.stop().unwrap();
    let data = profile.join("postgres");

    // Case 1: PostgreSQL starts and listens, then rejects auth permanently.
    // Must fail fast (not spin 30s), stop the running child, clear postmaster.pid, release lock.
    let hba_path = data.join("pg_hba.conf");
    let original_hba = fs::read(&hba_path).unwrap();
    fs::write(&hba_path, "local all all reject\n").unwrap();
    let started = Instant::now();
    let err = Cluster::start(&bin, &profile, Mode::Joined).err();
    assert!(err.is_some());
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "permanent auth failure should not wait for full startup timeout: {:?}",
        started.elapsed()
    );
    assert!(!data.join("postmaster.pid").exists());
    // Restoring pg_hba.conf proves the child exited cleanly and the exclusive lock was released.
    fs::write(&hba_path, &original_hba).unwrap();
    let cluster = Cluster::start(&bin, &profile, Mode::Joined).unwrap();
    cluster.stop().unwrap();

    // Case 2: PostgreSQL exits immediately on invalid configuration.
    let auto_conf = data.join("postgresql.auto.conf");
    fs::write(&auto_conf, "invalid_setting = 1\n").unwrap();
    assert!(Cluster::start(&bin, &profile, Mode::Local).is_err());
    assert!(!data.join("postmaster.pid").exists());
    fs::write(&auto_conf, "").unwrap();

    // Case 3: Incompatible PG_VERSION is rejected before spawning postgres and left untouched.
    fs::write(data.join("PG_VERSION"), "17\n").unwrap();
    assert!(Cluster::start(&bin, &profile, Mode::Local).is_err());
    assert_eq!(fs::read_to_string(data.join("PG_VERSION")).unwrap(), "17\n");
    assert!(!data.join("postmaster.pid").exists());

    // Case 4: Non-PostgreSQL directory at profile/postgres is untouched.
    let non_pg = tmp.path().join("non-pg");
    let non_pg_data = non_pg.join("postgres");
    fs::create_dir_all(&non_pg_data).unwrap();
    fs::write(non_pg_data.join("sentinel.txt"), "keep").unwrap();
    assert!(Cluster::start(&bin, &non_pg, Mode::Local).is_err());
    assert_eq!(
        fs::read_to_string(non_pg_data.join("sentinel.txt")).unwrap(),
        "keep"
    );
    assert!(!non_pg_data.join("PG_VERSION").exists());
}

#[test]
fn non_18_initdb_and_broken_symlink_leave_profile_clean() {
    let tmp = hyperidle_domain::temp::TempDir::new().unwrap();
    let fake_bin = tmp.path().join("bin");
    fs::create_dir_all(&fake_bin).unwrap();
    let invoked = tmp.path().join("initdb-invoked");
    write_executable(
        &fake_bin.join("initdb"),
        &format!(
            "#!/bin/sh\nset -eu\ntouch \"{}\"\nwhile [ $# -gt 0 ]; do\n  if [ \"$1\" = \"-D\" ]; then dir=\"$2\"; shift 2; else shift; fi\ndone\nmkdir -p \"$dir\"\nprintf '17\\n' > \"$dir/PG_VERSION\"\n",
            invoked.display()
        ),
    );

    // Wrong-version initdb must NOT move staging into profile/postgres.
    let fresh = tmp.path().join("fresh");
    assert!(Cluster::start(&fake_bin, &fresh, Mode::Joined).is_err());
    assert!(invoked.exists());
    assert!(!fresh.join("postgres").exists());

    // Broken symlink at profile/postgres must NOT invoke initdb or overwrite the symlink.
    fs::remove_file(&invoked).unwrap();
    let broken = tmp.path().join("broken");
    fs::create_dir_all(&broken).unwrap();
    symlink(tmp.path().join("missing-target"), broken.join("postgres")).unwrap();
    assert!(Cluster::start(&fake_bin, &broken, Mode::Joined).is_err());
    assert!(
        !invoked.exists(),
        "initdb must not run when profile/postgres already exists as a broken symlink"
    );
    assert!(
        fs::symlink_metadata(broken.join("postgres"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
}
