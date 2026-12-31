//! A start the old app had a message for says which, on stdout, for real PostgreSQL and hosts.
use hyperidle_domain::startup::StartFailure;
use serde_json::{Value, json};
use std::{
    env, fs,
    os::unix::{
        fs::{PermissionsExt, symlink},
        net::UnixStream,
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

fn host(profile: &Path, resources: &Path, bin: &Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_hyperidle-host"));
    c.arg(profile)
        .env("HYPERIDLE_RESOURCES", resources)
        .env("HYPERIDLE_BIN_DIR", bin)
        .stderr(Stdio::null());
    c
}

/// Why this start failed.
fn failure(mut host: Command) -> StartFailure {
    let out = host.output().unwrap();
    assert!(!out.status.success());
    let said = String::from_utf8(out.stdout).unwrap();
    StartFailure::read(&said).unwrap_or_else(|| panic!("no reason in {said:?}"))
}

/// Starts, waits until the workspace is open, and stops.
fn starts(profile: &Path, resources: &Path, bin: &Path) {
    let mut child = host(profile, resources, bin).spawn().unwrap();
    let started = Instant::now();
    while !(profile.join("connection.json").exists()
        && UnixStream::connect(profile.join("host.sock")).is_ok())
    {
        assert!(child.try_wait().unwrap().is_none(), "host exited");
        assert!(started.elapsed() < Duration::from_secs(60));
        std::thread::sleep(Duration::from_millis(50));
    }
    unsafe { libc::kill(child.id() as _, libc::SIGTERM) };
    assert!(child.wait().unwrap().success());
}

/// The shipped resources with one more workspace migration.
fn with_migration(root: &Path, shipped: &Path, name: &str, sql: &str) -> PathBuf {
    let resources = root.join(name);
    for folder in ["framework/db/drizzle", "framework/runner-db/drizzle"] {
        let to = resources.join(folder);
        fs::create_dir_all(to.join("meta")).unwrap();
        for entry in fs::read_dir(shipped.join(folder)).unwrap() {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_file() {
                fs::copy(entry.path(), to.join(entry.file_name())).unwrap();
            }
        }
        fs::copy(
            shipped.join(folder).join("meta/_journal.json"),
            to.join("meta/_journal.json"),
        )
        .unwrap();
    }
    symlink(shipped.join("plugins"), resources.join("plugins")).unwrap();
    let folder = resources.join("framework/db/drizzle");
    let path = folder.join("meta/_journal.json");
    let mut journal: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let entries = journal["entries"].as_array_mut().unwrap();
    let last = entries.last().unwrap().clone();
    entries.push(json!({"idx":entries.len(),"version":last["version"],
        "when":last["when"].as_i64().unwrap() + 1,"tag":name,"breakpoints":true,
        "adds":true}));
    fs::write(path, journal.to_string()).unwrap();
    fs::write(folder.join(format!("{name}.sql")), sql).unwrap();
    resources
}

fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
    let bin = dir.join(name);
    fs::create_dir(&bin).unwrap();
    let server = bin.join("hyperidle-server");
    fs::write(&server, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(&server, fs::Permissions::from_mode(0o755)).unwrap();
    bin
}

#[test]
#[ignore = "packaged PostgreSQL and Rust binaries"]
fn each_failed_start_says_which_it_was() {
    let shipped = PathBuf::from(env::var_os("HYPERIDLE_RESOURCES").expect("HYPERIDLE_RESOURCES"));
    let bin = PathBuf::from(env::var_os("HYPERIDLE_BIN_DIR").expect("HYPERIDLE_BIN_DIR"));
    let temp = hyperidle_domain::temp::TempDir::new().unwrap();
    let profile = temp.path().join("Local");
    let data = profile.join("postgres");
    starts(&profile, &shipped, &bin);

    for held in ["host.lock", "postgres.lock"] {
        let lock = fs::File::options()
            .write(true)
            .open(profile.join(held))
            .unwrap();
        lock.lock().unwrap();
        assert_eq!(
            failure(host(&profile, &shipped, &bin)),
            StartFailure::Locked,
            "{held}"
        );
    }

    let broken = with_migration(temp.path(), &shipped, "9998_broken", "not sql at all");
    let StartFailure::Migration { error, data: shown } = failure(host(&profile, &broken, &bin))
    else {
        panic!("expected a failed migration");
    };
    assert!(
        error.starts_with("migration 9998_broken failed:"),
        "{error}"
    );
    assert_eq!(shown, data);
    let log = fs::read_to_string(profile.join("logs/server.log")).unwrap();
    assert!(log.contains("startup failed"), "{log}");

    assert_eq!(
        failure(host(
            &profile,
            &shipped,
            &script(temp.path(), "gone", "exit 3")
        )),
        StartFailure::ServerFailed("Service exited during startup".into())
    );
    let asked = Instant::now();
    assert_eq!(
        failure(host(
            &profile,
            &shipped,
            &script(temp.path(), "mute", "exec sleep 120")
        )),
        StartFailure::ServerSilent
    );
    assert!(asked.elapsed() >= Duration::from_secs(30));

    let newer = with_migration(temp.path(), &shipped, "9999_newer", "SELECT 1");
    // A start only needs to get past the migration; the runner of this bin folder is real.
    starts(&profile, &newer, &bin);
    let expected = |backup| StartFailure::Newer {
        folder: profile.clone(),
        backup,
    };
    for copy in fs::read_dir(&profile).unwrap() {
        let copy = copy.unwrap().path();
        if copy.to_string_lossy().contains("postgres-backup-") {
            fs::remove_dir_all(copy).unwrap();
        }
    }
    assert_eq!(failure(host(&profile, &shipped, &bin)), expected(false));
    fs::create_dir(profile.join("postgres-backup-20260101T000000000-abcdef")).unwrap();
    assert_eq!(failure(host(&profile, &shipped, &bin)), expected(true));
}
