use hyperidle_http::{Blocking, ClientRequest, Config, Reply};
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

/// Sends one request, which must be answered 200.
fn send(request: ClientRequest) -> Reply {
    let res = Blocking::new(Config::default())
        .send(&request, 1 << 20)
        .unwrap();
    assert_eq!(res.status, 200);
    res
}

fn auth_user_id(path: &Path, conn: &Value) -> String {
    let key = fs::read_to_string(path.join("key")).unwrap();
    let url = format!("http://127.0.0.1:{}/api/health/auth", conn["port"]);
    let res = send(ClientRequest::get(url).header("X-API-Key", key.trim()));
    let data: Value = serde_json::from_slice(&res.body).unwrap();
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
    let temp = hyperidle_domain::temp::TempDir::new().unwrap();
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
    let temp = hyperidle_domain::temp::TempDir::new().unwrap();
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

    let url = format!("http://127.0.0.1:{}/api/start", a["port"]);
    send(
        ClientRequest::post(url)
            .header("X-API-Key", key.trim())
            .json(r#"{"name":"Ada","company":"Studio"}"#),
    );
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
    // Not only closed: a program being started meanwhile would keep it locked.
    lock.unlock().unwrap();
    // Login leaves it stopped until the person starts it again.
    assert!(p.join("stopped").exists());

    checked(&p, cmd(&p, "start").output().unwrap());
    assert!(!p.join("stopped").exists());
    let b = read_connection(&p);
    assert_ne!(a["bootId"], b["bootId"]);
    assert_eq!(a["workspaceId"], b["workspaceId"]);
    assert!(!auth_user_id(&p, &b).is_empty());
}

#[test]
#[ignore = "requires native services and packaged PostgreSQL"]
fn verifies_boot_and_key_and_isolates_profiles_on_stop() {
    let temp = hyperidle_domain::temp::TempDir::new().unwrap();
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

#[test]
fn join_rejects_private_profile_before_launching_browser() {
    let dir = hyperidle_domain::temp::TempDir::new().unwrap();
    std::fs::write(dir.path().join("key"), "local").unwrap();
    let result = std::process::Command::new(env!("CARGO_BIN_EXE_hyperidle"))
        .arg("join")
        .arg(dir.path())
        .arg("https://example.invalid")
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("new profile"));
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn join_rolls_back_new_dir_rejects_symlink_marker_and_validates_joined_discovery() {
    let temp = hyperidle_domain::temp::TempDir::new().unwrap();

    // 1. Failing join on a brand-new profile must not leave the directory behind.
    let fresh = temp.path().join("nested/fresh-profile");
    let out = Command::new(env!("CARGO_BIN_EXE_hyperidle"))
        .arg("join")
        .arg(&fresh)
        .arg("http://example.invalid")
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(
        !fresh.exists(),
        "failed join left newly created profile directory behind"
    );
    assert!(
        !temp.path().join("nested").exists(),
        "failed join left newly created parent directory behind"
    );

    // 2. Private profile containing a symlinked joined.json must be rejected BEFORE spawning host.
    let bin = temp.path().join("stub-bin");
    fs::create_dir(&bin).unwrap();
    let invoked = temp.path().join("host-invoked");
    let host_stub = bin.join("hyperidle-host");
    fs::write(
        &host_stub,
        format!(
            "#!/bin/sh\necho invoked >> \"{}\"\nexit 1\n",
            invoked.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&host_stub, fs::Permissions::from_mode(0o755)).unwrap();

    let decoy = temp.path().join("decoy");
    fs::write(&decoy, "{}").unwrap();
    let private_dir = temp.path().join("private-with-symlink");
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&private_dir)
        .unwrap();
    fs::write(private_dir.join("key"), "local").unwrap();
    symlink(&decoy, private_dir.join("joined.json")).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_hyperidle"))
        .arg("join")
        .arg(&private_dir)
        .arg("https://example.invalid")
        .env("HYPERIDLE_BIN_DIR", &bin)
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(
        !invoked.exists(),
        "launcher spawned hyperidle-host despite symlinked joined.json"
    );

    // 3. Joined profile discovery verification: forged port-only connection.json or empty address
    // must be rejected on both start and stop.
    let joined_dir = temp.path().join("joined-discovery");
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&joined_dir)
        .unwrap();
    let wid = "5da661a5-412b-4ce3-b486-d8ca0bfba719";
    let boot = "6ea772b6-412b-4ce3-b486-d8ca0bfba719";
    fs::write(joined_dir.join("workspace-id"), wid).unwrap();
    fs::set_permissions(
        joined_dir.join("workspace-id"),
        fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    fs::write(
        joined_dir.join("joined.json"),
        format!(
            r#"{{"id":"{wid}","address":"https://team.example","team":"global","person":"ada"}}"#
        ),
    )
    .unwrap();
    fs::set_permissions(
        joined_dir.join("joined.json"),
        fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    let lock = File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(joined_dir.join("host.lock"))
        .unwrap();
    fs::set_permissions(
        joined_dir.join("host.lock"),
        fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    lock.try_lock().unwrap();

    // Serve ping/stop on host.sock in background thread.
    let listener = std::os::unix::net::UnixListener::bind(joined_dir.join("host.sock")).unwrap();
    listener.set_nonblocking(true).unwrap();
    let stop_flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stopped = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let sf = stop_flag.clone();
    let st = stopped.clone();
    let boot_s = boot.to_owned();
    let server = thread::spawn(move || {
        while !sf.load(std::sync::atomic::Ordering::Relaxed) {
            if let Ok((mut stream, _)) = listener.accept() {
                let _ = stream.set_nonblocking(false);
                let mut op = [0u8; 4];
                if stream.read_exact(&mut op).is_ok() {
                    if &op == b"ping" {
                        let _ = stream.write_all(boot_s.as_bytes());
                    } else if &op == b"stop" {
                        let mut got = [0u8; 36];
                        if stream.read_exact(&mut got).is_ok() && got == boot_s.as_bytes() {
                            st.store(true, std::sync::atomic::Ordering::SeqCst);
                            let _ = stream.write_all(b"ok");
                        }
                    }
                }
            }
            thread::sleep(Duration::from_millis(5));
        }
    });

    // Forged port-only connection.json inside a joined profile must be rejected by stop.
    fs::write(
        joined_dir.join("connection.json"),
        format!(r#"{{"workspaceId":"{wid}","bootId":"{boot}","protocol":1,"port":4321}}"#),
    )
    .unwrap();
    // The host writes it private; the writes below keep that.
    fs::set_permissions(
        joined_dir.join("connection.json"),
        fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    let out = cmd(&joined_dir, "stop").output().unwrap();
    assert!(
        !out.status.success(),
        "stop accepted forged port-only connection.json on a joined profile"
    );
    assert!(
        !stopped.load(std::sync::atomic::Ordering::SeqCst),
        "stop sent stop command despite forged port-only connection.json"
    );

    // Valid joined connection.json succeeds for start (reuses running host without spawning).
    fs::write(
        joined_dir.join("connection.json"),
        format!(
            r#"{{"workspaceId":"{wid}","bootId":"{boot}","protocol":1,"address":"https://team.example"}}"#
        ),
    )
    .unwrap();
    let out = cmd(&joined_dir, "start")
        .env("HYPERIDLE_BIN_DIR", &bin)
        .output()
        .unwrap();
    assert!(out.status.success(), "{:?}", out);
    assert!(
        !invoked.exists(),
        "start spawned host instead of reusing running joined host"
    );

    // Tampered empty address in both joined.json and connection.json must be rejected.
    fs::write(
        joined_dir.join("joined.json"),
        format!(r#"{{"id":"{wid}","address":"","team":"global","person":"ada"}}"#),
    )
    .unwrap();
    fs::write(
        joined_dir.join("connection.json"),
        format!(r#"{{"workspaceId":"{wid}","bootId":"{boot}","protocol":1,"address":""}}"#),
    )
    .unwrap();
    let out = cmd(&joined_dir, "stop").output().unwrap();
    assert!(
        !out.status.success(),
        "stop accepted empty address in joined discovery"
    );

    assert_eq!(
        String::from_utf8_lossy(&out.stderr).trim(),
        "Account mismatch"
    );
    stop_flag.store(true, std::sync::atomic::Ordering::Relaxed);
    server.join().unwrap();
    drop(lock);
}

#[test]
fn start_hands_on_why_the_host_could_not_start() {
    let temp = hyperidle_domain::temp::TempDir::new().unwrap();
    let bin = temp.path().join("stub-bin");
    fs::create_dir(&bin).unwrap();
    let host_stub = bin.join("hyperidle-host");
    let said = r#"{"backup":false,"error":"Please update","path":null,"startFailure":"mismatch"}"#;
    // Extra lines and non-UTF-8 bytes before the failure line must not hide it.
    fs::write(
        &host_stub,
        format!("#!/bin/sh\nprintf 'noise \\377 line\\n%s\\n' '{said}'\nexit 1\n"),
    )
    .unwrap();
    fs::set_permissions(&host_stub, fs::Permissions::from_mode(0o755)).unwrap();

    let prof = temp.path().join("joined");
    fs::DirBuilder::new().mode(0o700).create(&prof).unwrap();
    let out = cmd(&prof, "start")
        .env("HYPERIDLE_BIN_DIR", &bin)
        .output()
        .unwrap();
    assert!(!out.status.success());
    // Scripts reading stdout get nothing on failure; the reason rides stderr.
    assert!(
        out.stdout.is_empty(),
        "unexpected stdout: {:?}",
        String::from_utf8_lossy(&out.stdout)
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(
        stderr
            .lines()
            .find_map(hyperidle_domain::startup::StartFailure::read),
        Some(hyperidle_domain::startup::StartFailure::Mismatch(
            "Please update".into()
        )),
        "got: {stderr}"
    );
    assert!(stderr.contains("Version mismatch."), "got: {stderr}");
}
