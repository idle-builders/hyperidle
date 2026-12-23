mod support;
use hyperidle_storage::Store;
use postgres::{Client, NoTls};
use std::{
    io::{BufRead, BufReader},
    os::fd::AsRawFd,
    os::unix::{net::UnixStream, process::CommandExt},
    process::{Command, Stdio},
    sync::Arc,
    time::{Duration, Instant},
};

fn runner() -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_hyperidle-runner"));
    c.env_clear()
        .env("HYPERIDLE_API_KEY", "never-print-this")
        .env("HYPERIDLE_SPACES_DIR", "unused")
        .env(
            "DATABASE_URL",
            "host=external.invalid password=never-print-this",
        )
        .env("HYPERIDLE_SERVER_URL", "http://127.0.0.1:1");
    c
}
#[test]
fn invalid_config() {
    for (name, value) in [
        ("HYPERIDLE_PARENT_FD", "5"),
        ("HYPERIDLE_API_KEY", " "),
        ("HYPERIDLE_SERVER_URL", "http://example.org:1234"),
        (
            "DATABASE_URL",
            "host=external.invalid password=never-print-this",
        ),
    ] {
        let out = runner().env(name, value).output().unwrap();
        assert!(!out.status.success());
        let msg = String::from_utf8_lossy(&out.stderr);
        assert!(msg.contains(name), "{msg}");
        assert!(!msg.contains("never-print-this"));
    }
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn parent_and_signal_shutdown() {
    let url = std::env::var("HYPERIDLE_TEST_PG").unwrap();
    let mut temp = support::Databases {
        admin: Client::connect(&url, NoTls).unwrap(),
        names: vec![],
    };
    let remote = temp.prepare(&url, "ws", Store::LocalWorkspace, "db");
    let local = temp.prepare(&url, "local", Store::Runner, "runner-db");
    let rt = tokio::runtime::Runtime::new().unwrap();
    let addr=rt.block_on(async{
let (db,driver)=tokio_postgres::connect(&remote,NoTls).await.unwrap();
tokio::spawn(driver);
db.batch_execute("INSERT INTO users(id,name,role,kind,status,created_at,key_hash) VALUES('me','Me','member','human','active','2025',encode(sha256('never-print-this'),'hex'))").await.unwrap();
let app=hyperidle_server::router(hyperidle_server::Inbox::new(Arc::new(tokio::sync::RwLock::new(db))),"deployment","1").unwrap();
let listener=tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
let addr=listener.local_addr().unwrap();tokio::spawn(async move{axum::serve(listener,app).await.unwrap()});addr
});
    let dir = tempfile::tempdir().unwrap();
    for sig in [0, libc::SIGTERM, libc::SIGINT] {
        let (parent, child) = UnixStream::pair().unwrap();
        let fd = child.as_raw_fd();
        let mut cmd = runner();
        cmd.env("HYPERIDLE_PARENT_FD", "3")
            .env("DATABASE_URL", &local)
            .env("HYPERIDLE_SERVER_URL", format!("http://{addr}"))
            .env("HYPERIDLE_SPACES_DIR", dir.path())
            .stdout(Stdio::piped());
        unsafe {
            cmd.pre_exec(move || {
                if libc::dup2(fd, 3) < 0 || libc::fcntl(3, libc::F_SETFD, 0) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut process = cmd.spawn().unwrap();
        drop(child);
        let mut reply = String::new();
        BufReader::new(process.stdout.take().unwrap())
            .read_line(&mut reply)
            .unwrap();
        assert_eq!(reply, "ready\n");
        let start = Instant::now();
        let _held = if sig == 0 {
            drop(parent);
            None
        } else {
            unsafe {
                libc::kill(process.id() as _, sig);
            }
            Some(parent)
        };
        while process.try_wait().unwrap().is_none() {
            if start.elapsed() > Duration::from_secs(5) {
                process.kill().unwrap();
                process.wait().unwrap();
                panic!("did not stop")
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(process.wait().unwrap().success());
    }
}
