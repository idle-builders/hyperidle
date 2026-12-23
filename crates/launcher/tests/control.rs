use serde_json::Value;
use std::{
    env,
    fs::{self, File},
    io::{Read, Write},
    os::unix::{
        fs::{DirBuilderExt, PermissionsExt, symlink},
        net::UnixStream,
    },
    path::{Path, PathBuf},
    process::{Command, Output},
    thread,
    time::{Duration, Instant},
};

fn cmd(path: &Path, op: &str) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_hyperidle"));
    cmd.arg(op).arg(path);
    cmd
}

fn checked(path: &Path, out: Output) {
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    if let Ok(key) = fs::read_to_string(path.join("key")) {
        let key = key.trim();
        assert!(!key.is_empty());
        assert!(!stdout.contains(key), "key leaked to stdout");
        assert!(!stderr.contains(key), "key leaked to stderr");
    }
    assert!(out.status.success(), "{:?}\nstderr: {stderr}", out.status);
}

fn read_connection(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path.join("connection.json")).unwrap()).unwrap()
}

fn auth_user_id(path: &Path, conn: &Value) -> String {
    let key = fs::read_to_string(path.join("key")).unwrap();
    let mut res = ureq::get(format!("http://127.0.0.1:{}/api/health/auth", conn["port"]))
        .header("X-API-Key", key.trim())
        .call()
        .unwrap();
    assert_eq!(res.status(), 200);
    let data: Value = serde_json::from_slice(&res.body_mut().read_to_vec().unwrap()).unwrap();
    data["userId"].as_str().unwrap().to_owned()
}

fn stub_bin_dir(root: &Path, marker: &Path) -> PathBuf {
    let real_bin = env::var_os("HYPERIDLE_BIN_DIR")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_BIN_EXE_hyperidle"))
                .parent()
                .unwrap()
                .to_owned()
        });
    let dir = root.join("bin");
    fs::create_dir(&dir).unwrap();
    for name in ["hyperidle-host", "hyperidle-server", "hyperidle-runner"] {
        symlink(real_bin.join(name), dir.join(name)).unwrap();
    }
    let stub = dir.join("hyperidle-native");
    fs::write(
        &stub,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" >> \"{}\"\nexit 0\n",
            marker.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&stub, fs::Permissions::from_mode(0o755)).unwrap();
    dir
}

struct Cleanup<'a>(&'a Path);
impl Drop for Cleanup<'_> {
    fn drop(&mut self) {
        let _ = cmd(self.0, "stop").output();
    }
}

#[test]
fn rejects_invalid_paths_and_symlinks_and_allows_missing_stop() {
    let temp = tempfile::tempdir().unwrap();
    let missing = temp.path().join("does-not-exist");
    let out = cmd(&missing, "stop").output().unwrap();
    assert!(out.status.success(), "{:?}", out);
    assert!(!missing.exists(), "stop must not create missing profile");

    for bad in [
        Path::new("relative/profile"),
        Path::new("/"),
        Path::new("/."),
        Path::new("/tmp/../profile"),
    ] {
        for op in ["start", "open", "stop"] {
            let out = cmd(bad, op).output().unwrap();
            assert!(!out.status.success(), "{op} unexpectedly accepted {bad:?}");
        }
    }

    let real = temp.path().join("real");
    fs::DirBuilder::new().mode(0o700).create(&real).unwrap();
    let link = temp.path().join("link");
    symlink(&real, &link).unwrap();
    let link_slash = PathBuf::from(format!("{}/", link.display()));
    for target in [&link, &link_slash] {
        for op in ["start", "stop"] {
            let out = cmd(target, op).output().unwrap();
            assert!(
                !out.status.success(),
                "{op} unexpectedly accepted symlink {target:?}"
            );
        }
    }

    let file = temp.path().join("not-a-dir");
    fs::write(&file, b"x").unwrap();
    for op in ["start", "stop"] {
        let out = cmd(&file, op).output().unwrap();
        assert!(!out.status.success(), "{op} unexpectedly accepted file");
    }

    let empty_bin = temp.path().join("empty-bin");
    fs::create_dir(&empty_bin).unwrap();
    let uncreated = temp.path().join("no-window");
    let out = cmd(&uncreated, "open")
        .env("HYPERIDLE_BIN_DIR", &empty_bin)
        .output()
        .unwrap();
    assert!(
        !out.status.success(),
        "open succeeded without native window"
    );
    assert!(
        !uncreated.exists(),
        "open created profile dir when native window was missing"
    );
}

#[test]
#[ignore = "requires native services and packaged PostgreSQL"]
fn concurrent_open_reopen_and_stop() {
    let temp = tempfile::tempdir().unwrap();
    let p = temp.path().join("new");
    let p_slash = PathBuf::from(format!("{}/", p.display()));
    let marker = temp.path().join("window-args");
    let bin = stub_bin_dir(temp.path(), &marker);
    let _cleanup = Cleanup(&p);

    let start = Instant::now();
    std::thread::scope(|scope| {
        let a = scope.spawn(|| {
            cmd(&p_slash, "open")
                .env("HYPERIDLE_BIN_DIR", &bin)
                .output()
                .unwrap()
        });
        let b = cmd(&p, "start").output().unwrap();
        checked(&p, a.join().unwrap());
        checked(&p, b);
    });
    assert!(start.elapsed() < Duration::from_secs(30));

    // Stub window ran with normalized profile path and exited; background host must still live.
    let recorded = fs::read_to_string(&marker).unwrap();
    assert_eq!(recorded, format!("--profile\n{}\n", p.display()));

    let a = read_connection(&p);
    let key = fs::read_to_string(p.join("key")).unwrap();
    assert_eq!(auth_user_id(&p, &a), "");

    // Delayed ping after connect must still succeed (regression test for non-blocking accept on macOS).
    let mut delayed = UnixStream::connect(p.join("host.sock")).unwrap();
    delayed
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    thread::sleep(Duration::from_millis(80));
    delayed.write_all(b"ping").unwrap();
    let mut boot = [0u8; 36];
    delayed.read_exact(&mut boot).unwrap();
    assert_eq!(
        std::str::from_utf8(&boot).unwrap(),
        a["bootId"].as_str().unwrap()
    );

    // Wrong bootId on stop must be refused and leave host running.
    let mut wrong_stop = UnixStream::connect(p.join("host.sock")).unwrap();
    wrong_stop
        .set_read_timeout(Some(Duration::from_secs(1)))
        .unwrap();
    wrong_stop
        .write_all(b"stop00000000-0000-0000-0000-000000000000")
        .unwrap();
    let mut ack = [0u8; 2];
    assert!(wrong_stop.read_exact(&mut ack).is_err());

    let res = ureq::post(format!("http://127.0.0.1:{}/api/start", a["port"]))
        .header("X-API-Key", key.trim())
        .header("Content-Type", "application/json")
        .send(r#"{"name":"Ada","company":"Studio"}"#)
        .unwrap();
    assert_eq!(res.status(), 200);
    checked(&p, cmd(&p, "start").output().unwrap());
    assert_eq!(a, read_connection(&p));

    // Repeated stop is safe and drains all host/postgres artifacts.
    for _ in 0..2 {
        checked(&p, cmd(&p, "stop").output().unwrap());
    }
    for leaf in ["connection.json", "postgres/postmaster.pid", "host.sock"] {
        assert!(!p.join(leaf).exists(), "{leaf}");
    }
    let lock = File::open(p.join("host.lock")).unwrap();
    lock.try_lock().unwrap();
    drop(lock);

    checked(&p, cmd(&p, "start").output().unwrap());
    let b = read_connection(&p);
    assert_ne!(a["bootId"], b["bootId"]);
    assert_eq!(a["workspaceId"], b["workspaceId"]);
    assert!(!auth_user_id(&p, &b).is_empty());
}

#[test]
#[ignore = "requires native services and packaged PostgreSQL"]
fn verifies_boot_and_key_and_isolates_profiles_on_stop() {
    let temp = tempfile::tempdir().unwrap();
    let a_dir = temp.path().join("profile-a");
    let b_dir = temp.path().join("profile-b");
    let _cleanup_a = Cleanup(&a_dir);
    let _cleanup_b = Cleanup(&b_dir);

    checked(&a_dir, cmd(&a_dir, "start").output().unwrap());
    checked(&b_dir, cmd(&b_dir, "start").output().unwrap());

    let conn_a = read_connection(&a_dir);
    let conn_b = read_connection(&b_dir);
    assert_ne!(conn_a["workspaceId"], conn_b["workspaceId"]);
    assert_ne!(conn_a["bootId"], conn_b["bootId"]);

    // Tampered key must prevent reuse.
    let key_path = a_dir.join("key");
    let orig_key = fs::read_to_string(&key_path).unwrap();
    fs::write(&key_path, "deadbeef\n").unwrap();
    let bad_key = cmd(&a_dir, "start").output().unwrap();
    assert!(
        !bad_key.status.success(),
        "start reused host with wrong key"
    );
    fs::write(&key_path, &orig_key).unwrap();

    // Tampered bootId in connection.json must prevent reuse and prevent stop.
    let conn_path = a_dir.join("connection.json");
    let orig_conn = fs::read(&conn_path).unwrap();
    let mut forged = conn_a.clone();
    forged["bootId"] = Value::String("00000000-0000-0000-0000-000000000000".into());
    fs::write(&conn_path, serde_json::to_vec(&forged).unwrap()).unwrap();
    let bad_boot_start = cmd(&a_dir, "start").output().unwrap();
    assert!(
        !bad_boot_start.status.success(),
        "start reused host with mismatched bootId"
    );
    let bad_boot_stop = cmd(&a_dir, "stop").output().unwrap();
    assert!(
        !bad_boot_stop.status.success(),
        "stop accepted mismatched bootId"
    );
    fs::write(&conn_path, &orig_conn).unwrap();

    // Restored profile A still reuses cleanly.
    checked(&a_dir, cmd(&a_dir, "start").output().unwrap());
    assert_eq!(conn_a, read_connection(&a_dir));

    // Stopping profile A must drain A completely while leaving profile B untouched.
    checked(&a_dir, cmd(&a_dir, "stop").output().unwrap());
    for leaf in ["connection.json", "postgres/postmaster.pid", "host.sock"] {
        assert!(!a_dir.join(leaf).exists(), "profile A still has {leaf}");
    }
    assert_eq!(conn_b, read_connection(&b_dir));
    assert_eq!(auth_user_id(&b_dir, &conn_b), "");

    // Stopping profile B mid-shutdown (after connection.json is withdrawn) waits for drain cleanly.
    let boot_b = conn_b["bootId"].as_str().unwrap();
    let mut stream = UnixStream::connect(b_dir.join("host.sock")).unwrap();
    stream
        .write_all(format!("stop{boot_b}").as_bytes())
        .unwrap();
    let mut ack = [0u8; 2];
    stream.read_exact(&mut ack).unwrap();
    assert_eq!(&ack, b"ok");
    let deadline = Instant::now() + Duration::from_secs(5);
    while b_dir.join("connection.json").exists() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(5));
    }
    checked(&b_dir, cmd(&b_dir, "stop").output().unwrap());
    for leaf in ["connection.json", "postgres/postmaster.pid", "host.sock"] {
        assert!(!b_dir.join(leaf).exists(), "profile B still has {leaf}");
    }
    let lock_b = File::open(b_dir.join("host.lock")).unwrap();
    lock_b.try_lock().unwrap();
}
