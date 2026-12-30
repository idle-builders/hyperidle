use hyperidle_http::{Blocking, ClientRequest, Config};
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
            if root.join("joined.json").exists() {
                assert!(v.get("port").is_none());
                assert!(v["address"].is_string());
            } else {
                assert!(v["port"].as_u64().is_some_and(|p| p > 0 && p <= 65535));
            }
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
    let url = format!("http://127.0.0.1:{}/api/{path}", v["port"]);
    let request = ClientRequest::post(url)
        .header("X-API-Key", key.trim())
        .json(input);
    let res = Blocking::new(Config::default())
        .send(&request, 16 << 20)
        .unwrap();
    assert!(res.status < 400, "{path}: {}", res.status);
    serde_json::from_slice(&res.body).unwrap()
}

fn write_private(path: &Path, content: &str) {
    fs::write(path, content).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
}

fn write_executable(path: &Path, content: &str) {
    fs::write(path, content).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn lines(path: &Path) -> usize {
    fs::read_to_string(path).map_or(0, |s| s.lines().count())
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(started.elapsed() < Duration::from_secs(40), "{what}");
        std::thread::sleep(Duration::from_millis(25));
    }
}

/// One request on the control socket, and everything the host answers.
fn ask(root: &Path, request: &str) -> String {
    use std::io::{Read, Write};
    let mut s = UnixStream::connect(root.join("host.sock")).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    s.write_all(request.as_bytes()).unwrap();
    let mut reply = String::new();
    s.read_to_string(&mut reply).unwrap();
    reply
}

fn next_boot(root: &Path, old: &Value) -> Value {
    let mut new = Value::Null;
    until("services came back", || {
        fs::read(root.join("connection.json"))
            .ok()
            .and_then(|raw| serde_json::from_slice::<Value>(&raw).ok())
            .is_some_and(|b| {
                new = b;
                new["bootId"] != old["bootId"]
            })
    });
    new
}

fn log_of(profile: &Path) -> String {
    fs::read_to_string(profile.join("logs/server.log")).unwrap_or_default()
}

/// A bin folder with the real server and this script as the runner.
fn fake_runner(temp: &Path, name: &str, script: &str) -> std::path::PathBuf {
    let real = std::path::PathBuf::from(std::env::var_os("HYPERIDLE_BIN_DIR").unwrap());
    let bin = temp.join(name);
    fs::create_dir_all(&bin).unwrap();
    symlink(real.join("hyperidle-server"), bin.join("hyperidle-server")).unwrap();
    write_executable(
        &bin.join("hyperidle-runner"),
        &format!("#!/bin/sh\n{script}"),
    );
    bin
}

#[test]
fn rejects_pglite_data_paths_without_mutating_profile() {
    let temp = hyperidle_domain::temp::TempDir::new().unwrap();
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
    let temp = hyperidle_domain::temp::TempDir::new().unwrap();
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
    let temp = hyperidle_domain::temp::TempDir::new().unwrap();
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
        assert!(restart.elapsed() < Duration::from_secs(15));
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
    let temp = hyperidle_domain::temp::TempDir::new().unwrap();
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
    let temp = hyperidle_domain::temp::TempDir::new().unwrap();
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

    // 2. A runner that cannot start does not keep the workspace closed. Its whole group is
    //    killed, it is tried again, and a stop during a start is clean.
    {
        let p = temp.path().join("bad-start");
        let state = temp.path().join("bad-start-pids");
        let bin = fake_runner(
            temp.path(),
            "bin-bad-start",
            &format!(
                "trap '' TERM\nsleep 60 &\nsub=$!\nprintf '%s %s\\n' \"$$\" \"$sub\" >> \"{}\"\necho not-ready\nwait\n",
                state.display()
            ),
        );
        let mut cmd = command(&p);
        cmd.env("HYPERIDLE_BIN_DIR", &bin);
        let (mut host, v) = start_cmd(cmd, &p);
        api(&p, &v, "start", json!({"name":"Ada","company":"Studio"}));
        until("tried again", || lines(&state) >= 2);
        let pids: Vec<i32> = fs::read_to_string(&state)
            .unwrap()
            .lines()
            .next()
            .unwrap()
            .split(' ')
            .map(|pid| pid.parse().unwrap())
            .collect();
        for pid in pids {
            assert!(process_gone(pid, Duration::from_secs(5)), "{pid} leaked");
        }
        unsafe { libc::kill(host.0.id() as _, libc::SIGTERM) };
        assert!(host.0.wait().unwrap().success());
        for name in ["host.sock", "connection.json", "postgres/postmaster.pid"] {
            assert!(!p.join(name).exists(), "{name}");
        }
    }

    // 3. Runner writes extra stdout (no SIGPIPE) and exits non-zero on shutdown -> host exits non-zero
    {
        let p = temp.path().join("dirty-runner");
        let bin = temp.path().join("bin-dirty-runner");
        let observed = temp.path().join("discovery-during-drain");
        fs::create_dir_all(&bin).unwrap();
        symlink(
            real_bin.join("hyperidle-server"),
            bin.join("hyperidle-server"),
        )
        .unwrap();
        let ready_flag = temp.path().join("dirty-runner-ready");
        write_executable(
            &bin.join("hyperidle-runner"),
            &format!(
                "#!/bin/sh\necho ready\necho extra-log-line\n: > \"{2}\"\ncat <&3 >/dev/null 2>&1\nif [ -e \"{0}\" ]; then echo present > \"{1}\"; else echo absent > \"{1}\"; fi\nexit 42\n",
                p.join("connection.json").display(),
                observed.display(),
                ready_flag.display(),
            ),
        );
        let mut cmd = command(&p);
        cmd.env("HYPERIDLE_BIN_DIR", &bin);
        let (mut host, _) = start_cmd(cmd, &p);
        until("dirty runner up", || ready_flag.exists());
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
        assert_eq!(
            fs::read_to_string(&observed).unwrap().trim(),
            "absent",
            "connection.json must be withdrawn before draining the runner"
        );
        for name in ["host.sock", "connection.json", "postgres/postmaster.pid"] {
            assert!(!p.join(name).exists(), "{name}");
        }
    }

    // 4. A dead server or database is replaced in place. A second death within a minute stops the host.
    for (dir, victim) in [("a", "hyperidle-server"), ("b", "bin/postgres")] {
        // pgrep matches whole command lines, so the paths must not name a victim.
        let p = temp.path().join(dir);
        let bin = temp.path().join(format!("bin-{dir}"));
        fs::create_dir_all(&bin).unwrap();
        symlink(
            real_bin.join("hyperidle-server"),
            bin.join("hyperidle-server"),
        )
        .unwrap();
        write_executable(
            &bin.join("hyperidle-runner"),
            "#!/bin/sh\necho ready\ncat <&3 >/dev/null 2>&1\n",
        );
        let mut cmd = command(&p);
        cmd.env("HYPERIDLE_BIN_DIR", &bin);
        let (mut host, a) = start_cmd(cmd, &p);
        api(&p, &a, "start", json!({"name":"Ada","company":"Studio"}));
        let kill = |host: &Host| {
            let pid = pgrep_child(host.0.id(), victim).unwrap();
            assert_eq!(unsafe { libc::kill(pid, libc::SIGKILL) }, 0);
        };
        let started = Instant::now();
        if victim == "bin/postgres" {
            // A runner that restarted moments ago must not hide what really died.
            let old = pgrep_child(host.0.id(), "hyperidle-runner").unwrap();
            assert_eq!(unsafe { libc::kill(old, libc::SIGKILL) }, 0);
            while pgrep_child(host.0.id(), "hyperidle-runner").is_none_or(|pid| pid == old) {
                assert!(started.elapsed() < Duration::from_secs(15));
                std::thread::sleep(Duration::from_millis(25));
            }
        }
        kill(&host);
        let b = loop {
            assert!(
                host.0.try_wait().unwrap().is_none(),
                "host exited after {victim} died"
            );
            if let Ok(raw) = fs::read(p.join("connection.json"))
                && let Ok(b) = serde_json::from_slice::<Value>(&raw)
                && b["bootId"] != a["bootId"]
            {
                break b;
            }
            assert!(started.elapsed() < Duration::from_secs(40));
            std::thread::sleep(Duration::from_millis(50));
        };
        assert_eq!(a["workspaceId"], b["workspaceId"]);
        assert_eq!(
            api(&p, &b, "actions/open_user", json!({}))["data"]["user"]["name"],
            "Ada"
        );
        kill(&host);
        assert!(
            !host.0.wait().unwrap().success(),
            "repeated crash must stop"
        );
        // A killed database can't remove its own file. The next start handles that.
        assert_eq!(
            p.join("postgres/postmaster.pid").exists(),
            victim == "bin/postgres"
        );
        for name in ["host.sock", "connection.json"] {
            assert!(!p.join(name).exists(), "{name}");
        }
        // This folder never starts again, so free its shared memory here. A Mac allows only 32.
        if let Ok(lock) = fs::read_to_string(p.join("postgres/postmaster.pid")) {
            let id = lock.lines().nth(6).unwrap().split_whitespace().last();
            let id = id.unwrap().parse().unwrap();
            let freed = unsafe { libc::shmctl(id, libc::IPC_RMID, std::ptr::null_mut()) };
            assert_eq!(freed, 0);
        }
    }

    // 5. A runner that does not fit the server stays away. The workspace stays open, answers,
    //    recovers its database and stops. A local runner is never given a version to compare.
    {
        let p = temp.path().join("done");
        let bin = temp.path().join("bin-done");
        fs::create_dir_all(&bin).unwrap();
        symlink(
            real_bin.join("hyperidle-server"),
            bin.join("hyperidle-server"),
        )
        .unwrap();
        let starts = temp.path().join("starts");
        let saw_version = temp.path().join("saw-version");
        write_executable(
            &bin.join("hyperidle-runner"),
            &format!(
                "#!/bin/sh\necho x >> \"{}\"\nprintf '%s' \"${{HYPERIDLE_VERSION:-}}\" > \"{}\"\necho ready\nexit 78\n",
                starts.display(),
                saw_version.display(),
            ),
        );
        let mut cmd = command(&p);
        cmd.env("HYPERIDLE_BIN_DIR", &bin)
            .env("HYPERIDLE_VERSION", "9.9.9");
        let (mut host, v) = start_cmd(cmd, &p);
        until("runner ran", || lines(&starts) == 1);
        // Longer than the first wait before a restart.
        std::thread::sleep(Duration::from_secs(2));
        assert_eq!(fs::read_to_string(&starts).unwrap(), "x\n");
        assert_eq!(fs::read_to_string(&saw_version).unwrap(), "");
        api(&p, &v, "start", json!({"name":"Ada","company":"Studio"}));
        // Control socket still answers ping and closes call promptly while runner is gone.
        let boot = v["bootId"].as_str().unwrap();
        for _ in 0..2 {
            use std::io::{Read, Write};
            let mut s = UnixStream::connect(p.join("host.sock")).unwrap();
            s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            s.write_all(b"ping").unwrap();
            let mut got = [0u8; 36];
            s.read_exact(&mut got).unwrap();
            assert_eq!(&got, boot.as_bytes());
        }
        {
            use std::io::{Read, Write};
            let mut s = UnixStream::connect(p.join("host.sock")).unwrap();
            s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            let msg = format!(
                "call{}{}\n",
                boot,
                json!({"type":"state","agentId":"bot","reqId":"r1"})
            );
            s.write_all(msg.as_bytes()).unwrap();
            let mut reply = String::new();
            s.read_to_string(&mut reply).unwrap();
            assert_eq!(reply, "");
        }
        // Lost database while runner is gone still triggers clean recovery.
        let pg_pid = pgrep_child(host.0.id(), "bin/postgres").unwrap();
        assert_eq!(unsafe { libc::kill(pg_pid, libc::SIGKILL) }, 0);
        let started = Instant::now();
        let v2 = loop {
            assert!(
                host.0.try_wait().unwrap().is_none(),
                "host exited after postgres died with runner gone"
            );
            if let Ok(raw) = fs::read(p.join("connection.json"))
                && let Ok(b) = serde_json::from_slice::<Value>(&raw)
                && b["bootId"] != v["bootId"]
            {
                break b;
            }
            assert!(started.elapsed() < Duration::from_secs(30));
            std::thread::sleep(Duration::from_millis(50));
        };
        assert_eq!(
            api(&p, &v2, "actions/open_user", json!({}))["data"]["user"]["name"],
            "Ada"
        );
        std::thread::sleep(Duration::from_secs(2));
        assert_eq!(lines(&starts), 1, "final also after the services came back");
        // Stop via host.sock (used by `hyperidle stop` and sign-out) works with runner gone.
        {
            use std::io::{Read, Write};
            let mut s = UnixStream::connect(p.join("host.sock")).unwrap();
            s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            s.write_all(format!("stop{}", v2["bootId"].as_str().unwrap()).as_bytes())
                .unwrap();
            let mut ack = [0u8; 2];
            s.read_exact(&mut ack).unwrap();
            assert_eq!(&ack, b"ok");
        }
        assert!(host.0.wait().unwrap().success());
    }

    // 6. The host notices a dead database by itself, and tells the runner it wasn't a stop.
    {
        let p = temp.path().join("c");
        let bin = temp.path().join("bin-c");
        fs::create_dir_all(&bin).unwrap();
        let told = temp.path().join("told");
        let up = temp.path().join("up");
        write_executable(
            &bin.join("hyperidle-server"),
            "#!/bin/sh\necho 127.0.0.1:9\ncat <&3 >/dev/null 2>&1\n",
        );
        write_executable(
            &bin.join("hyperidle-runner"),
            &format!(
                "#!/bin/sh\ntrap 'echo lost >> \"{}\"; exit 1' USR1\n: > \"{}\"\necho ready\nwhile kill -0 $PPID; do sleep 0.1; done\n",
                told.display(),
                up.display()
            ),
        );
        let mut cmd = command(&p);
        cmd.env("HYPERIDLE_BIN_DIR", &bin);
        let (host, a) = start_cmd(cmd, &p);
        until("runner up", || up.exists());
        let pid = pgrep_child(host.0.id(), "bin/postgres").unwrap();
        assert_eq!(unsafe { libc::kill(pid, libc::SIGKILL) }, 0);
        let started = Instant::now();
        while !fs::read(p.join("connection.json"))
            .ok()
            .and_then(|raw| serde_json::from_slice::<Value>(&raw).ok())
            .is_some_and(|b| b["bootId"] != a["bootId"])
        {
            assert!(
                started.elapsed() < Duration::from_secs(20),
                "database death went unnoticed"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(fs::read_to_string(&told).unwrap(), "lost\n");
        // This runner ignores a normal stop, so don't wait for it.
        let runner = pgrep_child(host.0.id(), "hyperidle-runner").unwrap();
        unsafe { libc::kill(-runner, libc::SIGKILL) };
        drop(host);
    }

    // 7. A runner that ends by itself, also with 0, starts again after 1, 2, 4 s. While it
    //    waits the host answers, brings back a lost database, and a stop ends the wait.
    {
        let p = temp.path().join("again");
        let starts = temp.path().join("again-starts");
        let bin = fake_runner(
            temp.path(),
            "bin-again",
            &format!(
                "echo x >> \"{}\"\necho ready\necho boom >&2\nexit 0\n",
                starts.display()
            ),
        );
        let mut cmd = command(&p);
        cmd.env("HYPERIDLE_BIN_DIR", &bin);
        let started = Instant::now();
        let (mut host, v) = start_cmd(cmd, &p);
        api(&p, &v, "start", json!({"name":"Ada","company":"Studio"}));
        until("fourth start waited 8 s", || {
            lines(&starts) == 4
                && log_of(&p).contains(r#"will restart {"delay":8000,"quickFailures":4}"#)
        });
        assert!(started.elapsed() >= Duration::from_secs(6), "did not wait");
        let boot = v["bootId"].as_str().unwrap();
        assert_eq!(ask(&p, "ping"), boot);
        let call = json!({"type":"state","agentId":"bot","reqId":"r1"});
        assert_eq!(ask(&p, &format!("call{boot}{call}\n")), "");
        let pg = pgrep_child(host.0.id(), "bin/postgres").unwrap();
        assert_eq!(unsafe { libc::kill(pg, libc::SIGKILL) }, 0);
        let v2 = next_boot(&p, &v);
        until("fifth start waited 16 s", || {
            lines(&starts) == 5
                && log_of(&p).contains(r#"will restart {"delay":16000,"quickFailures":5}"#)
        });
        let stopped = Instant::now();
        let boot = v2["bootId"].as_str().unwrap();
        assert_eq!(ask(&p, &format!("stop{boot}")), "ok");
        assert!(host.0.wait().unwrap().success());
        assert!(stopped.elapsed() < Duration::from_secs(10), "waited out");
        assert_eq!(lines(&starts), 5);
        // What the runner itself wrote, the host and the database, all in the one private file.
        until("the runner's own output", || log_of(&p).contains("boom\n"));
        let log = log_of(&p);
        for said in [
            " [desktop] startApp {",
            " [desktop] boot:local server listening {",
            " [desktop] runner process exited {\"code\":0}",
            "database system is ready to accept connections",
        ] {
            assert!(log.contains(said), "{said}: {log}");
        }
        let meta = |path: &str| fs::metadata(p.join(path)).unwrap().permissions().mode() & 0o777;
        assert_eq!((meta("logs"), meta("logs/server.log")), (0o700, 0o600));
        // A local workspace is backed up beside its database from the start.
        let backups = fs::read_dir(&p)
            .unwrap()
            .filter(|e| {
                let name = e.as_ref().unwrap().file_name();
                name.to_string_lossy().starts_with("postgres-backup-")
            })
            .count();
        assert_eq!(backups, 1);
    }

    // 8. A runner that does not stop when asked gets 3 s, then it is killed.
    {
        let p = temp.path().join("deaf");
        let pid_file = temp.path().join("deaf-pid");
        let bin = fake_runner(
            temp.path(),
            "bin-deaf",
            &format!(
                "trap '' TERM\necho ready\necho $$ > \"{}\"\nwhile :; do sleep 0.1; done\n",
                pid_file.display()
            ),
        );
        let mut cmd = command(&p);
        cmd.env("HYPERIDLE_BIN_DIR", &bin);
        let (mut host, v) = start_cmd(cmd, &p);
        until("runner up", || lines(&pid_file) == 1);
        // Wait for the host to observe "ready" before asking it to stop.
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(ask(&p, "ping"), v["bootId"].as_str().unwrap());
        let pid = fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let stopped = Instant::now();
        unsafe { libc::kill(host.0.id() as _, libc::SIGTERM) };
        assert!(!host.0.wait().unwrap().success());
        let took = stopped.elapsed();
        assert!(took >= Duration::from_secs(3), "{took:?}");
        assert!(took < Duration::from_secs(15), "{took:?}");
        assert!(process_gone(pid, Duration::from_secs(2)));
    }

    // 9. A call during a hanging runner start does not delay ping or stop.
    {
        use std::io::{Read, Write};
        let p = temp.path().join("hang-call");
        let bin = fake_runner(temp.path(), "bin-hang-call", "sleep 60\n");
        let mut cmd = command(&p);
        cmd.env("HYPERIDLE_BIN_DIR", &bin);
        let (mut host, v) = start_cmd(cmd, &p);
        let boot = v["bootId"].as_str().unwrap().to_owned();
        let sock = p.join("host.sock");
        let call_boot = boot.clone();
        let caller = std::thread::spawn(move || {
            let mut s = UnixStream::connect(&sock).unwrap();
            s.set_read_timeout(Some(Duration::from_secs(15))).unwrap();
            let req = json!({"type":"state","agentId":"bot","reqId":"hang"});
            s.write_all(format!("call{call_boot}{req}\n").as_bytes())
                .unwrap();
            let mut reply = String::new();
            let _ = s.read_to_string(&mut reply);
            reply
        });
        std::thread::sleep(Duration::from_millis(150));
        let t0 = Instant::now();
        assert_eq!(ask(&p, "ping"), boot);
        assert_eq!(ask(&p, &format!("stop{boot}")), "ok");
        assert!(
            t0.elapsed() < Duration::from_secs(3),
            "stop delayed {:?}",
            t0.elapsed()
        );
        assert!(host.0.wait().unwrap().success());
        assert_eq!(caller.join().unwrap(), "");
    }

    // 10. An unwritable log does not keep anything from starting or make it fail.
    {
        let p = temp.path().join("nolog");
        fs::DirBuilder::new().mode(0o700).create(&p).unwrap();
        write_private(
            &p.join("workspace-id"),
            "5da661a5-412b-4ce3-b486-d8ca0bfba719",
        );
        fs::DirBuilder::new()
            .mode(0o700)
            .create(p.join("logs"))
            .unwrap();
        let log = p.join("logs/server.log");
        fs::write(&log, "").unwrap();
        fs::set_permissions(&log, fs::Permissions::from_mode(0o400)).unwrap();
        let ran = temp.path().join("nolog-ran");
        let bin = fake_runner(
            temp.path(),
            "bin-nolog",
            &format!(
                "i=0; while [ $i -lt 5000 ]; do echo line-$i >&2 || exit 1; i=$((i+1)); done\necho ok > \"{}\"\necho ready\ncat <&3 >/dev/null 2>&1\n",
                ran.display()
            ),
        );
        let mut cmd = command(&p);
        cmd.env("HYPERIDLE_BIN_DIR", &bin);
        let (mut host, v) = start_cmd(cmd, &p);
        until("runner started without log", || ran.exists());
        assert_eq!(
            ask(&p, &format!("stop{}", v["bootId"].as_str().unwrap())),
            "ok"
        );
        assert!(host.0.wait().unwrap().success());
        assert_eq!(fs::read_to_string(&log).unwrap(), "");
        fs::set_permissions(&log, fs::Permissions::from_mode(0o600)).unwrap();
    }

    // 11. A killed host leaves the log open: what the runner says on its way out still
    //     arrives, and it ends without failing on a write.
    {
        let p = temp.path().join("orphan");
        let pid_file = temp.path().join("orphan-pid");
        let bin = fake_runner(
            temp.path(),
            "bin-orphan",
            &format!(
                "echo ready\necho $$ > \"{}\"\ncat <&3 >/dev/null 2>&1\necho last words >&2 || exit 1\necho done >&2\n",
                pid_file.display()
            ),
        );
        let mut cmd = command(&p);
        cmd.env("HYPERIDLE_BIN_DIR", &bin);
        let (mut host, _) = start_cmd(cmd, &p);
        until("runner up", || lines(&pid_file) == 1);
        let pid = fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        host.0.kill().unwrap();
        host.0.wait().unwrap();
        assert!(process_gone(pid, Duration::from_secs(10)));
        until("the runner's last words", || {
            log_of(&p).contains("last words\ndone\n")
        });
        // The killed host's database is still up, and holds the log open.
        let pg = fs::read_to_string(p.join("postgres/postmaster.pid")).unwrap();
        let pg: i32 = pg.lines().next().unwrap().parse().unwrap();
        unsafe { libc::kill(pg, libc::SIGINT) };
        assert!(process_gone(pg, Duration::from_secs(10)));
    }

    // 12. A backup that fails says so in the log, and the workspace serves all the same.
    {
        let p = temp.path().join("nobackup");
        fs::DirBuilder::new().mode(0o700).create(&p).unwrap();
        write_private(
            &p.join("workspace-id"),
            "5da661a5-412b-4ce3-b486-d8ca0bfba719",
        );
        // Left over from a crash, and it cannot be removed.
        let left = p.join(".postgres-backup-20260101T000000000-aaaaaa");
        fs::create_dir_all(left.join("data")).unwrap();
        fs::write(left.join("data/file"), "").unwrap();
        fs::set_permissions(left.join("data"), fs::Permissions::from_mode(0o500)).unwrap();
        let (mut host, v) = start(&p);
        until("the failure in the log", || {
            log_of(&p).contains("\n[desktop] Database backup failed: Permission denied")
        });
        api(&p, &v, "start", json!({"name":"Ada","company":"Studio"}));
        assert_eq!(
            ask(&p, &format!("stop{}", v["bootId"].as_str().unwrap())),
            "ok"
        );
        assert!(host.0.wait().unwrap().success());
        fs::set_permissions(left.join("data"), fs::Permissions::from_mode(0o700)).unwrap();
    }
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "requires disposable local Keychain entries, PostgreSQL and service binaries"]
fn joined_hosts() {
    use hyperidle_profile::{Identity, save};
    if std::env::var_os("HYPERIDLE_TEST_KEYCHAIN").is_none() {
        return;
    }
    struct Cleanup(Vec<String>);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            for id in &self.0 {
                let _ = security_framework::passwords::delete_generic_password(
                    "com.hyperidle.workspace",
                    id,
                );
            }
        }
    }
    let temp = hyperidle_domain::temp::TempDir::new().unwrap();
    let mut cleanup = Cleanup(Vec::new());
    let p = temp.path().join("server");
    let (_host, v) = start_cmd(
        {
            let mut c = command(&p);
            c.env("HYPERIDLE_VERSION", "1.0");
            c
        },
        &p,
    );
    api(&p, &v, "start", json!({"name":"Ada","company":"Studio"}));
    let user = api(&p, &v, "actions/open_user", json!({}))["data"]["user"].clone();
    let identity = Identity {
        address: format!("http://127.0.0.1:{}", v["port"]),
        person: user["id"].as_str().unwrap().into(),
        team: user["teams"][0]["id"].as_str().unwrap().into(),
    };
    let key = fs::read_to_string(p.join("key")).unwrap();
    let a = temp.path().join("a");
    let b = temp.path().join("b");
    for path in [&a, &b] {
        save(path, &identity, &key).unwrap();
        cleanup
            .0
            .push(fs::read_to_string(path.join("workspace-id")).unwrap());
    }
    // Use the same executable for sign-in and reload so macOS grants the same Keychain ACL.
    let launch = |path: &Path| {
        let mut c = Command::new(std::env::current_exe().unwrap());
        c.args(["--exact", "joined_host_child", "--ignored", "--nocapture"])
            .env("HI_TEST_CHILD", path);
        start_cmd(c, path)
    };
    let (first, one) = launch(&a);
    let (second, two) = launch(&b);
    assert_ne!(one["workspaceId"], two["workspaceId"]);
    for (path, host, data) in [(&a, &first, &one), (&b, &second, &two)] {
        assert_eq!(data["address"], identity.address);
        assert!(!data.to_string().contains(&key));
        assert!(!path.join("key").exists());
        assert!(pgrep_child(host.0.id(), "hyperidle-server").is_none());
        assert!(pgrep_child(host.0.id(), "hyperidle-runner").is_some());
        assert!(save(path, &identity, &key).is_err());
    }
    let bot = api(
        &p,
        &v,
        "actions/edit_user",
        json!({"name":"Writer","kind":"ai","teams":["Studio"]}),
    )["data"]["user"]["id"]
        .clone();
    assert!(bot.is_string());
    let check = |path: &Path, discovery: &Value, op: &str, held: bool| {
        use std::io::{Read, Write};
        let mut socket = UnixStream::connect(path.join("host.sock")).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let msg = format!(
            "call{}{}\n",
            discovery["bootId"].as_str().unwrap(),
            json!({"type":op,"agentId":bot,"reqId":"move"})
        );
        socket.write_all(msg.as_bytes()).unwrap();
        let mut reply = String::new();
        socket.read_to_string(&mut reply).unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&reply).unwrap(),
            json!({"type":"state","reqId":"move","held":held,"movedAway":!held})
        );
    };
    check(&a, &one, "take", true);
    check(&b, &two, "take", true);
    check(&a, &one, "state", false);
    drop(first);
    save(&a, &identity, &key).unwrap();
    let (again, new) = launch(&a);
    assert_ne!(one["bootId"], new["bootId"]);
    assert_eq!(one["workspaceId"], new["workspaceId"]);
    check(&a, &new, "state", false);
    check(&b, &two, "state", true);
    drop(again);
    save(&a, &identity, "invalid-key").unwrap();
    let failed = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "joined_host_child", "--ignored", "--nocapture"])
        .env("HI_TEST_CHILD", &a)
        .output()
        .unwrap();
    assert!(!failed.status.success());
    assert!(a.join("signed-out").exists() && hyperidle_profile::load(&a).is_err());
    save(&a, &identity, &key).unwrap();
    let bin = temp.path().join("exit-bin");
    fs::create_dir(&bin).unwrap();
    write_executable(
        &bin.join("hyperidle-runner"),
        "#!/bin/sh\necho ready\nsleep 1\nexit 77\n",
    );
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.args(["--exact", "joined_host_child", "--ignored", "--nocapture"])
        .env("HI_TEST_CHILD", &a)
        .env("HYPERIDLE_BIN_DIR", &bin);
    let (mut signed_out, _) = start_cmd(cmd, &a);
    unsafe {
        libc::kill(signed_out.0.id() as _, libc::SIGTERM);
    }
    let deadline = Instant::now() + Duration::from_secs(8);
    while signed_out.0.try_wait().unwrap().is_none() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(a.join("signed-out").exists());
    assert!(!a.join("connection.json").exists());
    assert!(hyperidle_profile::load(&a).is_err());
    check(&b, &two, "state", true);
    save(&a, &identity, &key).unwrap();
    let (renewed, _) = launch(&a);
    drop(renewed);
    drop(second);
    assert_eq!(
        api(&p, &v, "actions/open_user", json!({}))["data"]["user"]["id"],
        identity.person
    );
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "child process for joined_hosts"]
fn joined_host_child() {
    if let Some(path) = std::env::var_os("HI_TEST_CHILD") {
        hyperidle_host::run(std::iter::once(path)).unwrap();
    }
}

#[test]
fn joined_profile_preflight_isolation_and_version_env() {
    use std::net::TcpListener;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    let temp = hyperidle_domain::temp::TempDir::new().unwrap();
    let id = "5da661a5-412b-4ce3-b486-d8ca0bfba719";

    // Loopback listener that flags if any preflight failure mistakenly reached the network.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = format!("http://{}", listener.local_addr().unwrap());
    listener.set_nonblocking(true).unwrap();
    let contacted = Arc::new(AtomicBool::new(false));
    let stop_flag = Arc::new(AtomicBool::new(false));
    let c_flag = contacted.clone();
    let s_flag = stop_flag.clone();
    let probe_thread = std::thread::spawn(move || {
        while !s_flag.load(Ordering::Relaxed) {
            if listener.accept().is_ok() {
                c_flag.store(true, Ordering::SeqCst);
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    });

    let join_cmd = |path: &Path, server: &str| {
        Command::new(env!("CARGO_BIN_EXE_hyperidle-host"))
            .arg(path)
            .arg("--join")
            .arg(server)
            .output()
            .unwrap()
    };

    // 1. Unknown flag without extra args reports unexpected arguments, not missing address.
    let out = Command::new(env!("CARGO_BIN_EXE_hyperidle-host"))
        .arg(temp.path().join("unknown-flag"))
        .arg("--bogus")
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("Unexpected arguments"),
        "got: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    // 2. Symlink to an empty dir must be rejected BEFORE contacting server/browser.
    let real_empty = temp.path().join("real-empty");
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&real_empty)
        .unwrap();
    let link_empty = temp.path().join("link-empty");
    symlink(&real_empty, &link_empty).unwrap();
    assert!(!join_cmd(&link_empty, &addr).status.success());

    // 3. Regular file at profile path must be rejected BEFORE contacting server.
    let file_profile = temp.path().join("file-profile");
    fs::write(&file_profile, "x").unwrap();
    assert!(!join_cmd(&file_profile, &addr).status.success());

    // 4. World-readable host.lock on existing joined profile rejected BEFORE contacting server.
    let bad_lock = temp.path().join("joined-bad-lock");
    fs::DirBuilder::new().mode(0o700).create(&bad_lock).unwrap();
    write_private(&bad_lock.join("workspace-id"), id);
    write_private(
        &bad_lock.join("joined.json"),
        &json!({"id": id, "address": addr, "team": "global", "person": "ada"}).to_string(),
    );
    fs::write(bad_lock.join("host.lock"), "").unwrap();
    fs::set_permissions(
        bad_lock.join("host.lock"),
        fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    assert!(!join_cmd(&bad_lock, &addr).status.success());

    // 5. Corrupted joined profile containing local `key` marker rejected BEFORE contacting server.
    let mixed = temp.path().join("joined-mixed");
    fs::DirBuilder::new().mode(0o700).create(&mixed).unwrap();
    write_private(&mixed.join("workspace-id"), id);
    write_private(
        &mixed.join("joined.json"),
        &json!({"id": id, "address": addr, "team": "global", "person": "ada"}).to_string(),
    );
    write_private(&mixed.join("key"), "local-secret");
    assert!(!join_cmd(&mixed, &addr).status.success());

    // 6. Joined profile with mismatched workspace-id rejected BEFORE contacting server.
    let mismatched = temp.path().join("joined-mismatch");
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&mismatched)
        .unwrap();
    write_private(
        &mismatched.join("workspace-id"),
        "00000000-0000-0000-0000-000000000000",
    );
    write_private(
        &mismatched.join("joined.json"),
        &json!({"id": id, "address": addr, "team": "global", "person": "ada"}).to_string(),
    );
    assert!(!join_cmd(&mismatched, &addr).status.success());

    // 7. Rejoin against a different workspace address rejected BEFORE contacting server.
    let other_ws = temp.path().join("joined-other-ws");
    fs::DirBuilder::new().mode(0o700).create(&other_ws).unwrap();
    write_private(&other_ws.join("workspace-id"), id);
    write_private(
        &other_ws.join("joined.json"),
        &json!({"id": id, "address": "https://other.example", "team": "global", "person": "ada"})
            .to_string(),
    );
    assert!(!join_cmd(&other_ws, &addr).status.success());

    // 8. Running joined profile (locked host.lock) rejected BEFORE contacting server.
    let running = temp.path().join("joined-running");
    fs::DirBuilder::new().mode(0o700).create(&running).unwrap();
    write_private(&running.join("workspace-id"), id);
    write_private(
        &running.join("joined.json"),
        &json!({"id": id, "address": addr, "team": "global", "person": "ada"}).to_string(),
    );
    let lock = fs::File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(running.join("host.lock"))
        .unwrap();
    fs::set_permissions(running.join("host.lock"), fs::Permissions::from_mode(0o600)).unwrap();
    lock.try_lock().unwrap();
    assert!(!join_cmd(&running, &addr).status.success());
    drop(lock);

    stop_flag.store(true, Ordering::Relaxed);
    probe_thread.join().unwrap();
    assert!(
        !contacted.load(Ordering::SeqCst),
        "preflight validation failure must not contact remote server"
    );

    // 9. Damaged joined profile (has runner/ subdir + workspace-id, missing joined.json)
    // must NOT silently turn into a private local profile or mint a local key.
    let damaged = temp.path().join("damaged-joined");
    fs::DirBuilder::new().mode(0o700).create(&damaged).unwrap();
    write_private(&damaged.join("workspace-id"), id);
    fs::DirBuilder::new()
        .mode(0o700)
        .create(damaged.join("runner"))
        .unwrap();
    let out = command(&damaged).output().unwrap();
    assert!(
        !out.status.success(),
        "damaged joined profile without joined.json must fail"
    );
    assert!(
        !damaged.join("key").exists(),
        "must not mint local key in damaged joined profile"
    );
    assert!(
        !damaged.join("installed-plugins").exists(),
        "must not create installed-plugins in damaged joined profile"
    );
}
