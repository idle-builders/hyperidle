#![cfg(unix)]
use hyperidle_storage::cluster::{Cluster, Mode};
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

struct CleanupPid {
    pid: Option<i32>,
    socket: Option<PathBuf>,
}

impl Drop for CleanupPid {
    fn drop(&mut self) {
        if let Some(pid) = self.pid {
            unsafe {
                libc::kill(pid, libc::SIGINT);
            }
            let deadline = Instant::now() + Duration::from_secs(10);
            while Instant::now() < deadline && process_alive(pid) {
                thread::sleep(Duration::from_millis(25));
            }
            if process_alive(pid) {
                unsafe {
                    libc::kill(-pid, libc::SIGKILL);
                }
            }
        }
        if let Some(socket) = &self.socket {
            let _ = fs::remove_file(socket.join(".s.PGSQL.5432"));
            let _ = fs::remove_file(socket.join(".s.PGSQL.5432.lock"));
            let _ = fs::remove_dir(socket);
        }
    }
}

struct RemovePath(PathBuf);

impl Drop for RemovePath {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn pg_bin() -> PathBuf {
    PathBuf::from(std::env::var_os("HI_POSTGRES_BIN").unwrap())
}

fn process_alive(pid: i32) -> bool {
    unsafe { libc::kill(pid, 0) == 0 }
}

fn read_pid(profile: &Path) -> i32 {
    fs::read_to_string(profile.join("postgres/postmaster.pid"))
        .unwrap()
        .lines()
        .next()
        .unwrap()
        .parse()
        .unwrap()
}

fn spawn_and_kill_host(profile: &Path) -> (i32, PathBuf) {
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--ignored", "--exact", "restart_after_host_loss"])
        .env("HI_CRASH_TEST_PROFILE", profile)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    for _ in 0..400 {
        if profile.join("ready").exists() || child.try_wait().unwrap().is_some() {
            break;
        }
        thread::sleep(Duration::from_millis(25));
    }
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(profile.join("ready").exists());
    let pid = read_pid(profile);
    let socket = PathBuf::from(fs::read_to_string(profile.join("postgres.lock")).unwrap());
    (pid, socket)
}

#[test]
#[ignore = "requires PostgreSQL 18 binaries"]
fn restart_after_host_loss() {
    let bin = pg_bin();
    if let Some(profile) = std::env::var_os("HI_CRASH_TEST_PROFILE") {
        let path = PathBuf::from(profile);
        let host = Cluster::start(&bin, &path, Mode::Joined).unwrap();
        host.runner()
            .unwrap()
            .batch_execute("CREATE TABLE durable AS SELECT 7 AS day")
            .unwrap();
        fs::write(path.join("ready"), "").unwrap();
        thread::sleep(Duration::from_secs(60));
        return;
    }
    let profile = hyperidle_domain::temp::TempDir::new().unwrap();
    let path = profile.path();
    let (old_pid, old_socket) = spawn_and_kill_host(path);
    let mut cleanup = CleanupPid {
        pid: Some(old_pid),
        socket: Some(old_socket.clone()),
    };
    let host = Cluster::start(&bin, path, Mode::Joined).unwrap();
    cleanup.pid = None;
    cleanup.socket = None;
    assert_ne!(read_pid(path), old_pid);
    assert!(!old_socket.exists());
    assert_eq!(
        host.runner()
            .unwrap()
            .query_one("TABLE durable", &[])
            .unwrap()
            .get::<_, i32>(0),
        7
    );
    host.stop().unwrap();
}

#[test]
#[ignore = "requires PostgreSQL 18 binaries"]
fn restart_after_host_and_postgres_loss() {
    let bin = pg_bin();
    let profile = hyperidle_domain::temp::TempDir::new().unwrap();
    let path = profile.path();
    let (old_pid, old_socket) = spawn_and_kill_host(path);
    let mut cleanup = CleanupPid {
        pid: Some(old_pid),
        socket: Some(old_socket.clone()),
    };
    assert_eq!(unsafe { libc::kill(-old_pid, libc::SIGKILL) }, 0);
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline && process_alive(old_pid) {
        thread::sleep(Duration::from_millis(25));
    }
    assert!(!process_alive(old_pid));
    cleanup.pid = None;
    assert!(path.join("postgres/postmaster.pid").exists());
    assert!(old_socket.join(".s.PGSQL.5432").exists());

    let host = Cluster::start(&bin, path, Mode::Joined).unwrap();
    cleanup.socket = None;
    assert!(!old_socket.exists());
    assert_eq!(
        host.runner()
            .unwrap()
            .query_one("TABLE durable", &[])
            .unwrap()
            .get::<_, i32>(0),
        7
    );
    host.stop().unwrap();
}

#[test]
#[ignore = "requires PostgreSQL 18 binaries"]
fn refuses_to_signal_other_server_via_pid_file() {
    let bin = pg_bin();
    let other_dir = hyperidle_domain::temp::TempDir::new().unwrap();
    let other = Cluster::start(&bin, other_dir.path(), Mode::Joined).unwrap();
    let other_pid = read_pid(other_dir.path());

    let profile = hyperidle_domain::temp::TempDir::new().unwrap();
    let path = profile.path();
    let (own_pid, own_socket) = spawn_and_kill_host(path);
    let _cleanup = CleanupPid {
        pid: Some(own_pid),
        socket: Some(own_socket),
    };

    let pid_file = path.join("postgres/postmaster.pid");
    let original = fs::read_to_string(&pid_file).unwrap();
    let mut lines: Vec<&str> = original.lines().collect();
    let forged_pid = other_pid.to_string();
    lines[0] = &forged_pid;
    fs::write(&pid_file, format!("{}\n", lines.join("\n"))).unwrap();

    assert!(Cluster::start(&bin, path, Mode::Joined).is_err());
    assert!(process_alive(other_pid));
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
}

#[test]
#[ignore = "requires PostgreSQL 18 binaries"]
fn refuses_other_server_socket_and_non_private_socket() {
    let bin = pg_bin();
    let other_dir = hyperidle_domain::temp::TempDir::new().unwrap();
    let other = Cluster::start(&bin, other_dir.path(), Mode::Joined).unwrap();
    let other_socket = fs::read_to_string(other_dir.path().join("postgres.lock")).unwrap();

    let profile = hyperidle_domain::temp::TempDir::new().unwrap();
    let path = profile.path();
    let (own_pid, own_socket) = spawn_and_kill_host(path);
    let mut cleanup = CleanupPid {
        pid: Some(own_pid),
        socket: Some(own_socket.clone()),
    };

    let lock_file = path.join("postgres.lock");
    fs::write(&lock_file, &other_socket).unwrap();
    assert!(Cluster::start(&bin, path, Mode::Joined).is_err());
    assert_eq!(
        other
            .runner()
            .unwrap()
            .query_one("SELECT 1", &[])
            .unwrap()
            .get::<_, i32>(0),
        1
    );

    let link = PathBuf::from(format!("/tmp/hi-pg-sym{}", std::process::id()));
    let _remove_link = RemovePath(link.clone());
    symlink(&own_socket, &link).unwrap();
    fs::write(&lock_file, link.as_os_str().as_encoded_bytes()).unwrap();
    let symlink_err = Cluster::start(&bin, path, Mode::Joined).err().unwrap();
    assert!(symlink_err.to_string().contains("not privately owned"));
    assert!(process_alive(own_pid));

    fs::set_permissions(&own_socket, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(&lock_file, own_socket.as_os_str().as_encoded_bytes()).unwrap();
    let non_private = Cluster::start(&bin, path, Mode::Joined);
    let _ = fs::set_permissions(&own_socket, fs::Permissions::from_mode(0o700));
    let non_private_err = non_private.err().unwrap();
    assert!(non_private_err.to_string().contains("not privately owned"));
    assert!(process_alive(own_pid));

    let host = Cluster::start(&bin, path, Mode::Joined).unwrap();
    cleanup.pid = None;
    cleanup.socket = None;
    assert_eq!(
        host.runner()
            .unwrap()
            .query_one("TABLE durable", &[])
            .unwrap()
            .get::<_, i32>(0),
        7
    );
    host.stop().unwrap();
    other.stop().unwrap();
}
