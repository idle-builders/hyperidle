use serde_json::{Value, json};
use std::{
    fs,
    os::unix::{
        fs::{DirBuilderExt, PermissionsExt, symlink},
        net::{UnixListener, UnixStream},
    },
    path::Path,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

fn command(root: &Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_hyperidle-host"));
    c.arg(root).stdout(Stdio::null());
    c
}

struct Host(Child);
impl Drop for Host {
    fn drop(&mut self) {
        if self.0.try_wait().unwrap().is_none() {
            unsafe {
                libc::kill(self.0.id() as _, libc::SIGTERM);
            }
        }
        let start = Instant::now();
        while self.0.try_wait().unwrap().is_none() {
            if start.elapsed() > Duration::from_secs(15) {
                let _ = self.0.kill();
                let _ = self.0.wait();
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

fn is_uuid(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

fn process_gone(pid: i32, timeout: Duration) -> bool {
    let start = Instant::now();
    loop {
        if unsafe { libc::kill(pid, 0) } != 0
            && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
        {
            return true;
        }
        if start.elapsed() >= timeout {
            return false;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn pgrep_child(parent_pid: u32, pattern: &str) -> Option<i32> {
    let child = Command::new("pgrep")
        .args(["-P", &parent_pid.to_string(), "-f", pattern])
        .output()
        .unwrap();
    String::from_utf8(child.stdout)
        .unwrap()
        .lines()
        .next()
        .and_then(|s| s.trim().parse::<i32>().ok())
}

fn start_cmd(mut cmd: Command, root: &Path) -> (Host, Value) {
    let mut h = Host(cmd.spawn().unwrap());
    let start = Instant::now();
    loop {
        assert!(h.0.try_wait().unwrap().is_none(), "host exited");
        if let Ok(bytes) = fs::read(root.join("connection.json"))
            && UnixStream::connect(root.join("host.sock")).is_ok()
        {
            let v: Value = serde_json::from_slice(&bytes).unwrap();
            let workspace = fs::read_to_string(root.join("workspace-id")).unwrap();
            let workspace = workspace.trim();
            assert!(is_uuid(workspace), "workspace-id must match local.rs uuid");
            assert_eq!(v["workspaceId"].as_str(), Some(workspace));
            let boot = v["bootId"].as_str().unwrap();
            assert!(is_uuid(boot), "bootId must match local.rs uuid");
            assert_eq!(v["protocol"], 1);
            assert!(v["port"].as_u64().is_some_and(|p| p > 0 && p <= 65535));
            assert!(v.get("key").is_none());
            return (h, v);
        }
        assert!(start.elapsed() < Duration::from_secs(40));
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn start(root: &Path) -> (Host, Value) {
    start_cmd(command(root), root)
}

fn api(root: &Path, v: &Value, path: &str, input: Value) -> Value {
    let key = fs::read_to_string(root.join("key")).unwrap();
    let mut res = ureq::post(format!("http://127.0.0.1:{}/api/{path}", v["port"]))
        .header("X-API-Key", key.trim())
        .header("Content-Type", "application/json")
        .send(input.to_string().as_str())
        .unwrap();
    serde_json::from_slice(&res.body_mut().read_to_vec().unwrap()).unwrap()
}

fn write_private(path: &Path, content: &str) {
    fs::write(path, content).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
}

fn write_executable(path: &Path, content: &str) {
    fs::write(path, content).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn rejects_pglite_data_paths_without_mutating_profile() {
    let temp = tempfile::tempdir_in("/tmp").unwrap();
    let id = "5da661a5-412b-4ce3-b486-d8ca0bfba719";

    // 1. Electron-style hyperidle-pg without workspace-id
    let p1 = temp.path().join("electron-pg");
    fs::create_dir_all(p1.join("hyperidle-pg")).unwrap();
    fs::set_permissions(&p1, fs::Permissions::from_mode(0o755)).unwrap();
    let out = command(&p1).output().unwrap();
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("Import the existing workspace"),
        "expected PGlite import error, got: {stderr}"
    );
    assert!(!p1.join("host.lock").exists());
    assert_eq!(
        fs::symlink_metadata(&p1).unwrap().permissions().mode() & 0o777,
        0o755
    );

    // 2. runner-pg with workspace-id (old PGlite runner store)
    let p2 = temp.path().join("runner-pg-direct");
    fs::create_dir_all(p2.join("runner-pg")).unwrap();
    write_private(&p2.join("workspace-id"), id);
    let out = command(&p2).output().unwrap();
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("Import the existing workspace"),
        "expected PGlite import error for runner-pg, got: {stderr}"
    );
    assert!(!p2.join("host.lock").exists());

    // 3. runner/runner-pg with workspace-id (native-local.ts PGlite runner store)
    let p3 = temp.path().join("runner-pg-nested");
    fs::create_dir_all(p3.join("runner/runner-pg")).unwrap();
    write_private(&p3.join("workspace-id"), id);
    let out = command(&p3).output().unwrap();
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("Import the existing workspace"),
        "expected PGlite import error for runner/runner-pg, got: {stderr}"
    );
    assert!(!p3.join("host.lock").exists());

    // 4. Dangling symlink at hyperidle-pg
    let p4 = temp.path().join("dangling-pg");
    fs::create_dir_all(&p4).unwrap();
    write_private(&p4.join("workspace-id"), id);
    symlink(temp.path().join("does-not-exist"), p4.join("hyperidle-pg")).unwrap();
    let out = command(&p4).output().unwrap();
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("Import the existing workspace"),
        "expected PGlite import error for dangling hyperidle-pg symlink, got: {stderr}"
    );
    assert!(!p4.join("host.lock").exists());
}

#[test]
fn rejects_unsafe_profile_key_lock_and_socket_states() {
    let temp = tempfile::tempdir_in("/tmp").unwrap();
    let id = "5da661a5-412b-4ce3-b486-d8ca0bfba719";

    // Relative path rejected
    let out = command(Path::new("relative-profile")).output().unwrap();
    assert!(!out.status.success());

    // Symlink profile directory WITH trailing slash rejected
    let real_dir = temp.path().join("real-target");
    fs::DirBuilder::new().mode(0o700).create(&real_dir).unwrap();
    let link_dir = temp.path().join("link-profile");
    symlink(&real_dir, &link_dir).unwrap();
    let trailing = format!("{}/", link_dir.display());
    let out = command(Path::new(&trailing)).output().unwrap();
    assert!(
        !out.status.success(),
        "symlink profile with trailing slash must be rejected"
    );
    assert!(!real_dir.join("host.lock").exists());

    // Non-hyphenated workspace-id (which local.rs rejects) must be rejected
    let p_bad_id = temp.path().join("bad-uuid");
    fs::DirBuilder::new().mode(0o700).create(&p_bad_id).unwrap();
    write_private(
        &p_bad_id.join("workspace-id"),
        "5da661a5412b4ce3b486d8ca0bfba719",
    );
    let out = command(&p_bad_id).output().unwrap();
    assert!(
        !out.status.success(),
        "non-hyphenated workspace-id must be rejected to match local.rs"
    );
    assert!(!p_bad_id.join("key").exists());

    // Missing original key when postgres exists (must not mint a new key)
    let p_missing_key = temp.path().join("missing-key");
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&p_missing_key)
        .unwrap();
    write_private(&p_missing_key.join("workspace-id"), id);
    fs::create_dir(p_missing_key.join("postgres")).unwrap();
    let out = command(&p_missing_key).output().unwrap();
    assert!(!out.status.success());
    assert!(!p_missing_key.join("key").exists());

    // World-readable key rejected without leaking key contents in stderr
    let p_bad_key_perm = temp.path().join("bad-key-perm");
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&p_bad_key_perm)
        .unwrap();
    write_private(&p_bad_key_perm.join("workspace-id"), id);
    let secret = "super-secret-do-not-print-key-value";
    fs::write(p_bad_key_perm.join("key"), secret).unwrap();
    fs::set_permissions(
        p_bad_key_perm.join("key"),
        fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    let out = command(&p_bad_key_perm).output().unwrap();
    assert!(!out.status.success());
    assert!(!String::from_utf8_lossy(&out.stderr).contains(secret));

    // Symlink key rejected
    let p_sym_key = temp.path().join("sym-key");
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&p_sym_key)
        .unwrap();
    write_private(&p_sym_key.join("workspace-id"), id);
    let outside = temp.path().join("outside-key");
    write_private(&outside, "valid-key");
    symlink(&outside, p_sym_key.join("key")).unwrap();
    assert!(!command(&p_sym_key).output().unwrap().status.success());

    // Hardlinked key rejected
    let p_hard_key = temp.path().join("hard-key");
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&p_hard_key)
        .unwrap();
    write_private(&p_hard_key.join("workspace-id"), id);
    fs::hard_link(&outside, p_hard_key.join("key")).unwrap();
    assert!(!command(&p_hard_key).output().unwrap().status.success());

    // World-readable host.lock rejected
    let p_bad_lock = temp.path().join("bad-lock");
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&p_bad_lock)
        .unwrap();
    write_private(&p_bad_lock.join("workspace-id"), id);
    fs::write(p_bad_lock.join("host.lock"), "").unwrap();
    fs::set_permissions(
        p_bad_lock.join("host.lock"),
        fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    let out = command(&p_bad_lock).output().unwrap();
    assert!(
        !out.status.success(),
        "world-readable host.lock must be rejected"
    );

    // Non-stale host.sock connect error (EACCES on 0o000 socket) must NOT delete host.sock
    let p_perm_sock = temp.path().join("perm-sock");
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&p_perm_sock)
        .unwrap();
    write_private(&p_perm_sock.join("workspace-id"), id);
    write_private(&p_perm_sock.join("key"), "valid-key-123456");
    let sock_path = p_perm_sock.join("host.sock");
    let _listener = UnixListener::bind(&sock_path).unwrap();
    fs::set_permissions(&sock_path, fs::Permissions::from_mode(0o000)).unwrap();
    let out = command(&p_perm_sock).output().unwrap();
    assert!(!out.status.success());
    assert!(
        sock_path.symlink_metadata().is_ok(),
        "host.sock must not be deleted on non-ConnectionRefused connect error"
    );
    fs::set_permissions(&sock_path, fs::Permissions::from_mode(0o600)).unwrap();
}

#[test]
#[ignore = "packaged PostgreSQL and Rust binaries"]
fn private_hosts() {
    let temp = tempfile::tempdir_in("/tmp").unwrap();
    let p = temp.path().join("one");
    let (host, a) = start(&p);
    let t = api(&p, &a, "start", json!({"name":"Ada","company":"Studio"}));
    assert!(t["threadId"].is_string());
    let bot = api(
        &p,
        &a,
        "actions/edit_user",
        json!({"name":"Writer","kind":"ai","teams":["Studio"]}),
    )["data"]["user"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let call = |kind: &str, req: &str, read: bool| {
        use std::io::{Read, Write};
        let mut sock = UnixStream::connect(p.join("host.sock")).unwrap();
        sock.set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let data = json!({"type":kind,"agentId":bot,"reqId":req});
        let msg = format!("call{}{}\n", a["bootId"].as_str().unwrap(), data);
        sock.write_all(msg.as_bytes()).unwrap();
        if !read {
            sock.read_exact(&mut [0u8; 1]).unwrap();
            return;
        }
        let mut reply = String::new();
        sock.read_to_string(&mut reply).unwrap();
        let v: Value = serde_json::from_str(&reply).unwrap();
        assert_eq!(
            v,
            json!({"type":"state","reqId":req,"held":true,"movedAway":false})
        );
    };
    // Wrong bootId on call must be ignored without reply.
    {
        use std::io::{Read, Write};
        let mut sock = UnixStream::connect(p.join("host.sock")).unwrap();
        sock.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let wrong = "00000000-0000-0000-0000-000000000000";
        let msg = format!(
            "call{wrong}{}\n",
            json!({"type":"state","agentId":bot,"reqId":"wrong-boot"})
        );
        sock.write_all(msg.as_bytes()).unwrap();
        let mut reply = Vec::new();
        sock.read_to_end(&mut reply).unwrap();
        assert!(reply.is_empty());
    }
    // Dropped reply (client closes immediately before reading) followed by state reread.
    {
        use std::io::Write;
        let mut sock = UnixStream::connect(p.join("host.sock")).unwrap();
        let data = json!({"type":"take","agentId":bot,"reqId":"drop-immediate"});
        let msg = format!("call{}{}\n", a["bootId"].as_str().unwrap(), data);
        sock.write_all(msg.as_bytes()).unwrap();
        drop(sock);
    }
    call("take", "lost", false);
    call("state", "confirm", true);
    let folders = |mut data: serde_json::Value| {
        use std::io::{Read, Write};
        let mut sock = UnixStream::connect(p.join("host.sock")).unwrap();
        sock.set_read_timeout(Some(Duration::from_secs(15)))
            .unwrap();
        data["agentId"] = json!(bot);
        data["reqId"] = json!("folders");
        writeln!(sock, "call{}{}", a["bootId"].as_str().unwrap(), data).unwrap();
        let mut reply = String::new();
        sock.read_to_string(&mut reply).unwrap();
        let result: serde_json::Value = serde_json::from_str(&reply).unwrap();
        assert_eq!(result["type"], "folders");
        assert_eq!(result["reqId"], "folders");
        result["data"].clone()
    };
    let project = temp.path().join("long project name ".repeat(8));
    fs::create_dir(&project).unwrap();
    fs::write(project.join("source"), "intact").unwrap();
    for i in 0..15 {
        assert_eq!(
            folders(json!({"type":"folder_add","path":project,"name":format!("project-{i}")})),
            json!({"ok":true})
        );
    }
    let list = folders(json!({"type":"folder_list"}));
    assert!(list.to_string().len() > 2048);
    assert_eq!(list.as_array().unwrap().len(), 15);
    assert_eq!(
        folders(json!({"type":"folder_remove","name":"project-0"})),
        json!({"ok":true})
    );
    assert_eq!(
        fs::read_to_string(project.join("source")).unwrap(),
        "intact"
    );
    let key = fs::read(p.join("key")).unwrap();
    // Duplicate host fails and leaves live host & discovery intact
    assert!(!command(&p).status().unwrap().success());
    assert!(p.join("connection.json").exists());
    assert!(UnixStream::connect(p.join("host.sock")).is_ok());

    let pid = pgrep_child(host.0.id(), "hyperidle-runner").unwrap();
    assert_eq!(unsafe { libc::kill(pid, libc::SIGKILL) }, 0);
    let restart = Instant::now();
    while !pgrep_child(host.0.id(), "hyperidle-runner").is_some_and(|next| next != pid) {
        assert!(restart.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(
        api(&p, &a, "actions/open_user", json!({}))["data"]["user"]["name"],
        "Ada"
    );
    let q = temp.path().join("two");
    let (other, b) = start(&q);
    assert_ne!(a["workspaceId"], b["workspaceId"]);
    assert_ne!(key, fs::read(q.join("key")).unwrap());
    assert!(api(&q, &b, "actions/open_user", json!({}))["data"]["user"].is_null());
    call("state", "restarted", true);
    drop(host);
    for name in ["host.sock", "connection.json", "postgres/postmaster.pid"] {
        assert!(!p.join(name).exists(), "{name}");
    }
    let (reopened, c) = start(&p);
    assert_ne!(a["bootId"], c["bootId"]);
    assert_eq!(a["workspaceId"], c["workspaceId"]);
    assert_eq!(key, fs::read(p.join("key")).unwrap());
    assert_eq!(
        api(&p, &c, "actions/open_user", json!({}))["data"]["user"]["name"],
        "Ada"
    );
    drop(reopened);
    drop(other);
}

#[test]
#[ignore = "packaged PostgreSQL and Rust binaries"]
fn recovers_stale_host_after_sigkill_and_preserves_uppercase_workspace_id() {
    let temp = tempfile::tempdir_in("/tmp").unwrap();
    let p = temp.path().join("stale");
    fs::DirBuilder::new().mode(0o700).create(&p).unwrap();
    let upper_id = "5DA661A5-412B-4CE3-B486-D8CA0BFBA719";
    write_private(&p.join("workspace-id"), upper_id);

    let (mut host, a) = start(&p);
    assert_eq!(
        a["workspaceId"].as_str(),
        Some(upper_id),
        "connection.json must preserve workspace-id verbatim for local.rs"
    );
    let t = api(&p, &a, "start", json!({"name":"Ada","company":"Studio"}));
    assert!(t["threadId"].is_string());
    let runner_pid = pgrep_child(host.0.id(), "hyperidle-runner").unwrap();
    let server_pid = pgrep_child(host.0.id(), "hyperidle-server").unwrap();
    let key = fs::read(p.join("key")).unwrap();

    // Abruptly kill the host with SIGKILL (simulating crash / power loss)
    host.0.kill().unwrap();
    let _ = host.0.wait().unwrap();
    drop(host);

    // Runner must exit on parent fd 3 loss; stale files remain on disk
    assert!(
        process_gone(runner_pid, Duration::from_secs(10)),
        "orphaned runner {runner_pid} did not exit on host SIGKILL"
    );
    assert!(p.join("host.sock").symlink_metadata().is_ok());
    assert!(p.join("connection.json").exists());
    assert!(p.join("postgres/postmaster.pid").exists());

    assert!(
        process_gone(server_pid, Duration::from_secs(10)),
        "orphaned server {server_pid} did not exit on host SIGKILL"
    );
    let (reopened, b) = start(&p);
    assert_eq!(b["workspaceId"].as_str(), Some(upper_id));
    assert_ne!(a["bootId"], b["bootId"]);
    assert_eq!(key, fs::read(p.join("key")).unwrap());
    assert_eq!(
        api(&p, &b, "actions/open_user", json!({}))["data"]["user"]["name"],
        "Ada"
    );
    drop(reopened);
    for name in ["host.sock", "connection.json", "postgres/postmaster.pid"] {
        assert!(!p.join(name).exists(), "{name}");
    }
}

#[test]
#[ignore = "packaged PostgreSQL and Rust binaries"]
fn rollback_and_supervision_failure_paths() {
    let temp = tempfile::tempdir_in("/tmp").unwrap();
    let real_bin = std::env::var_os("HYPERIDLE_BIN_DIR")
        .map(std::path::PathBuf::from)
        .expect("HYPERIDLE_BIN_DIR required for ignored test");

    // 1. Server prints port 0 -> host must reject and roll back PG + server + socket
    {
        let p = temp.path().join("bad-addr");
        let bin = temp.path().join("bin-bad-addr");
        fs::create_dir_all(&bin).unwrap();
        let pid_file = temp.path().join("bad-addr-server.pid");
        write_executable(
            &bin.join("hyperidle-server"),
            &format!(
                "#!/bin/sh\necho $$ > \"{}\"\necho 127.0.0.1:0\nsleep 60\n",
                pid_file.display()
            ),
        );
        symlink(
            real_bin.join("hyperidle-runner"),
            bin.join("hyperidle-runner"),
        )
        .unwrap();
        let started = Instant::now();
        let out = command(&p).env("HYPERIDLE_BIN_DIR", &bin).output().unwrap();
        assert!(!out.status.success(), "127.0.0.1:0 must be rejected");
        assert!(started.elapsed() < Duration::from_secs(15));
        let spid: i32 = fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert!(process_gone(spid, Duration::from_secs(5)));
        for name in ["host.sock", "connection.json", "postgres/postmaster.pid"] {
            assert!(!p.join(name).exists(), "{name}");
        }
    }

    // 2. Unready runner prints bad line, ignores fd 3, spawns grandchild -> fast rollback, kills group
    {
        let p = temp.path().join("bad-runner");
        let bin = temp.path().join("bin-bad-runner");
        fs::create_dir_all(&bin).unwrap();
        symlink(
            real_bin.join("hyperidle-server"),
            bin.join("hyperidle-server"),
        )
        .unwrap();
        let state = temp.path().join("bad-runner-pids");
        write_executable(
            &bin.join("hyperidle-runner"),
            &format!(
                "#!/bin/sh\ntrap '' TERM\nsleep 60 &\nsub=$!\nprintf '%s\\n%s\\n' \"$$\" \"$sub\" > \"{0}\"\necho not-ready\nwait\n",
                state.display()
            ),
        );
        let started = Instant::now();
        let out = command(&p).env("HYPERIDLE_BIN_DIR", &bin).output().unwrap();
        assert!(!out.status.success());
        let recorded = fs::read_to_string(&state).unwrap();
        let mut lines = recorded.lines();
        let rpid: i32 = lines.next().unwrap().parse().unwrap();
        let sub_pid: i32 = lines.next().unwrap().parse().unwrap();
        assert!(process_gone(rpid, Duration::from_secs(5)), "runner leaked");
        assert!(
            process_gone(sub_pid, Duration::from_secs(5)),
            "runner grandchild {sub_pid} leaked (process group not killed)"
        );
        for name in ["host.sock", "connection.json", "postgres/postmaster.pid"] {
            assert!(!p.join(name).exists(), "{name}");
        }
        assert!(
            started.elapsed() < Duration::from_secs(35),
            "rollback took too long: {:?}",
            started.elapsed()
        );
    }

    // 3. Runner writes extra stdout (no SIGPIPE) and exits non-zero on shutdown -> host exits non-zero
    {
        let p = temp.path().join("dirty-runner");
        let bin = temp.path().join("bin-dirty-runner");
        fs::create_dir_all(&bin).unwrap();
        symlink(
            real_bin.join("hyperidle-server"),
            bin.join("hyperidle-server"),
        )
        .unwrap();
        write_executable(
            &bin.join("hyperidle-runner"),
            "#!/bin/sh\necho ready\necho extra-log-line\ncat <&3 >/dev/null 2>&1\nexit 42\n",
        );
        let mut cmd = command(&p);
        cmd.env("HYPERIDLE_BIN_DIR", &bin);
        let (mut host, _) = start_cmd(cmd, &p);
        std::thread::sleep(Duration::from_millis(200));
        assert!(
            host.0.try_wait().unwrap().is_none(),
            "extra stdout from runner should not crash runner or host"
        );
        unsafe {
            libc::kill(host.0.id() as _, libc::SIGTERM);
        }
        let status = host.0.wait().unwrap();
        assert!(
            !status.success(),
            "dirty child exit on shutdown must not report exit 0"
        );
        for name in ["host.sock", "connection.json", "postgres/postmaster.pid"] {
            assert!(!p.join(name).exists(), "{name}");
        }
    }

    // 4. Server crash stops host, withdraws discovery before runner drain, stops PG cleanly
    {
        let p = temp.path().join("server-crash");
        let bin = temp.path().join("bin-server-crash");
        fs::create_dir_all(&bin).unwrap();
        symlink(
            real_bin.join("hyperidle-server"),
            bin.join("hyperidle-server"),
        )
        .unwrap();
        let observed = temp.path().join("discovery-during-drain");
        write_executable(
            &bin.join("hyperidle-runner"),
            &format!(
                "#!/bin/sh\necho ready\ncat <&3 >/dev/null 2>&1\nif [ -e \"{}\" ]; then echo present > \"{}\"; else echo absent > \"{}\"; fi\nexit 0\n",
                p.join("connection.json").display(),
                observed.display(),
                observed.display()
            ),
        );
        let mut cmd = command(&p);
        cmd.env("HYPERIDLE_BIN_DIR", &bin);
        let (mut host, _) = start_cmd(cmd, &p);
        let spid = pgrep_child(host.0.id(), "hyperidle-server").unwrap();
        assert_eq!(unsafe { libc::kill(spid, libc::SIGKILL) }, 0);
        let status = host.0.wait().unwrap();
        assert!(!status.success(), "server crash must exit host non-zero");
        assert_eq!(
            fs::read_to_string(&observed).unwrap().trim(),
            "absent",
            "connection.json must be withdrawn before draining runner on error exit"
        );
        for name in ["host.sock", "connection.json", "postgres/postmaster.pid"] {
            assert!(!p.join(name).exists(), "{name}");
        }
    }
}
