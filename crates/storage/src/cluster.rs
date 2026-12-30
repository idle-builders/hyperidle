//! One private server per profile. Only the background host owns this handle.
mod recovery;
use crate::backup::Backups;
use hyperidle_domain::temp::TempDir;
use hyperidle_pg::blocking::{Client, Config, error::SqlState};
use std::{
    error::Error,
    fs::{self, DirBuilder, File},
    io::ErrorKind,
    os::unix::{
        fs::{DirBuilderExt, OpenOptionsExt},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    thread,
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

const STARTUP_TIMEOUT: Duration = Duration::from_secs(30);
const FAST_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(10);
const IMMEDIATE_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Local,
    Joined,
}

#[derive(Clone, Copy)]
struct Timeouts {
    startup: Duration,
    fast_shutdown: Duration,
    immediate_shutdown: Duration,
}

impl Default for Timeouts {
    fn default() -> Self {
        Self {
            startup: STARTUP_TIMEOUT,
            fast_shutdown: FAST_SHUTDOWN_TIMEOUT,
            immediate_shutdown: IMMEDIATE_SHUTDOWN_TIMEOUT,
        }
    }
}

/// A locked file, unlocked when dropped. Closing it is not enough: a program another thread is
/// starting right now still has a copy of it, and the lock with it.
struct Lock(File);
impl Drop for Lock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

pub struct Cluster {
    child: Child,
    _socket: TempDir,
    _owner: Lock,
    data: PathBuf,
    pub(crate) config: Config,
    mode: Mode,
    timeouts: Timeouts,
}

fn check_pg_version(data: &Path) -> Result<()> {
    if fs::read_to_string(data.join("PG_VERSION"))?.trim() != "18" {
        return Err("expected PostgreSQL 18 data directory".into());
    }
    Ok(())
}

fn init_data(bin: &Path, profile: &Path, data: &Path) -> Result<()> {
    let staging = hyperidle_domain::temp::TempDir::new_in(profile)?;
    let result = Command::new(bin.join("initdb"))
        .arg("-D")
        .arg(staging.path())
        .args([
            "--username=hyperidle",
            "--encoding=UTF8",
            "--locale-provider=libc",
            "--lc-collate=C",
            "--lc-ctype=en_US.UTF-8",
            "--auth-local=trust",
            "--auth-host=reject",
        ])
        .output()?;
    if !result.status.success() {
        let stderr = String::from_utf8_lossy(&result.stderr);
        let msg = stderr.trim();
        return Err(if msg.is_empty() {
            format!("initdb exited with {}", result.status).into()
        } else {
            msg.to_owned().into()
        });
    }
    check_pg_version(staging.path())?;
    fs::rename(staging.path(), data)?;
    let _ = staging.keep();
    Ok(())
}

fn is_startup_retryable(err: &hyperidle_pg::blocking::Error) -> bool {
    err.as_db_error()
        .is_none_or(|db| db.code() == &SqlState::CANNOT_CONNECT_NOW)
}

fn check_exit(status: ExitStatus) -> Result<()> {
    if status.success() {
        Ok(())
    } else {
        Err(format!("PostgreSQL exited with {status}").into())
    }
}

impl Cluster {
    pub fn start(bin: &Path, profile: &Path, mode: Mode) -> Result<Self> {
        Self::start_with_timeouts(bin, profile, mode, Timeouts::default())
    }

    fn start_with_timeouts(
        bin: &Path,
        profile: &Path,
        mode: Mode,
        timeouts: Timeouts,
    ) -> Result<Self> {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(profile)?;
        let owner = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .read(true)
            .open(profile.join("postgres.lock"))?;
        // Made before the socket folder, so it is freed after it, however the start ends.
        let owner = Lock(owner);
        owner.0.try_lock().map_err(|e| match e {
            fs::TryLockError::WouldBlock => Box::<dyn Error>::from(crate::Refused::Held),
            fs::TryLockError::Error(e) => e.into(),
        })?;
        let data = profile.join("postgres");
        match fs::symlink_metadata(&data) {
            Err(e) if e.kind() == ErrorKind::NotFound => init_data(bin, profile, &data)?,
            Err(e) => return Err(e.into()),
            Ok(_) => check_pg_version(&data)?,
        }
        // macOS Unix socket paths have a short fixed length, even for long profile names.
        let socket = TempDir::with_prefix("/tmp", "hi-pg-")?;
        let mut config = Config::new();
        config
            .host_path(socket.path())
            .port(5432)
            .user("hyperidle")
            .connect_timeout(Duration::from_secs(1));
        recovery::prepare(&data, &owner.0, socket.path())?;
        let child = Command::new(bin.join("postgres"))
            .arg("-D")
            .arg(&data)
            .arg("-k")
            .arg(socket.path())
            .args([
                "-p",
                "5432",
                "-c",
                "listen_addresses=",
                "-c",
                "unix_socket_permissions=0700",
                "-c",
                "shared_buffers=16MB",
                "-c",
                "max_connections=20",
                // The server's error output reaches the workspace's log. Stored values stay out.
                "-c",
                "log_error_verbosity=terse",
                "-c",
                "log_min_error_statement=panic",
            ])
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .spawn()?;
        let mut cluster = Self {
            child,
            _socket: socket,
            _owner: owner,
            data,
            config,
            mode,
            timeouts,
        };
        let deadline = Instant::now() + timeouts.startup;
        let mut admin = loop {
            if let Some(status) = cluster.child.try_wait()? {
                return Err(format!("PostgreSQL exited during startup ({status})").into());
            }
            match cluster.connect("postgres") {
                Ok(db) => break db,
                Err(e) if !is_startup_retryable(&e) => return Err(e.into()),
                Err(e) if Instant::now() >= deadline => {
                    if let Some(status) = cluster.child.try_wait()? {
                        return Err(format!("PostgreSQL exited during startup ({status})").into());
                    }
                    return Err(e.into());
                }
                Err(_) => thread::sleep(Duration::from_millis(25)),
            }
        };
        for name in ["runner", "workspace"] {
            if name == "workspace" && mode == Mode::Joined {
                continue;
            }
            if admin
                .query_opt("SELECT 1 FROM pg_database WHERE datname=$1", &[&name])?
                .is_none()
            {
                admin.batch_execute(&format!("CREATE DATABASE {name}"))?;
            }
        }
        drop(admin);
        Ok(cluster)
    }

    fn connect(&self, name: &str) -> std::result::Result<Client, hyperidle_pg::blocking::Error> {
        self.config.clone().dbname(name).connect()
    }

    pub fn socket_dir(&self) -> &Path {
        self._socket.path()
    }

    pub fn exited(&mut self) -> Result<bool> {
        Ok(self.child.try_wait()?.is_some())
    }

    pub fn runner(&self) -> Result<Client> {
        Ok(self.connect("runner")?)
    }

    pub fn workspace(&self) -> Result<Client> {
        if self.mode == Mode::Joined {
            return Err("joined profile has no local workspace".into());
        }
        Ok(self.connect("workspace")?)
    }

    /// Hourly copies of a local workspace's database. A shared one is kept by its server.
    /// Drop them before stopping the cluster.
    pub fn backups(&self, failed: impl FnMut(String) + Send + 'static) -> Option<Backups> {
        (self.mode == Mode::Local)
            .then(|| Backups::start(self.config.clone(), self.data.clone(), failed))
    }

    pub fn stop(mut self) -> Result<()> {
        self.shutdown()
    }

    fn wait_exit(&mut self, timeout: Duration) -> std::io::Result<Option<ExitStatus>> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(status) = self.child.try_wait()? {
                return Ok(Some(status));
            }
            if Instant::now() >= deadline {
                return Ok(None);
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn signal(pid: libc::pid_t, sig: libc::c_int) -> std::io::Result<()> {
        // SAFETY: Caller only passes a positive PID or negative PGID of our unreaped child.
        if unsafe { libc::kill(pid, sig) } != 0 {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() != Some(libc::ESRCH) {
                return Err(err);
            }
        }
        Ok(())
    }

    fn shutdown(&mut self) -> Result<()> {
        if let Some(status) = self.child.try_wait()? {
            return check_exit(status);
        }
        let pid = libc::pid_t::try_from(self.child.id())
            .ok()
            .filter(|&p| p > 0)
            .ok_or("invalid child PID")?;
        // The unreaped Child owns this PID (and PGID via process_group(0)).
        // SIGINT requests PostgreSQL fast shutdown: disconnects clients and checkpoints.
        Self::signal(pid, libc::SIGINT)?;
        if let Some(status) = self.wait_exit(self.timeouts.fast_shutdown)? {
            return check_exit(status);
        }
        // Escalate to immediate shutdown (SIGQUIT), then SIGKILL the whole process group.
        let _ = Self::signal(pid, libc::SIGQUIT);
        if self.wait_exit(self.timeouts.immediate_shutdown)?.is_none() {
            let _ = Self::signal(-pid, libc::SIGKILL);
            let _ = self.child.wait();
        }
        Err("PostgreSQL did not complete fast shutdown in time".into())
    }
}

impl Drop for Cluster {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn process_is_gone(pid: libc::pid_t) -> bool {
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            if unsafe { libc::kill(pid, 0) } != 0
                && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
            {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn failed_startup_kills_sigint_ignoring_child_group_and_cleans_resources() {
        let tmp = hyperidle_domain::temp::TempDir::new().unwrap();
        let bin = tmp.path().join("bin");
        let profile = tmp.path().join("profile");
        let data = profile.join("postgres");
        fs::create_dir_all(&bin).unwrap();
        fs::create_dir_all(&data).unwrap();
        fs::write(data.join("PG_VERSION"), "18\n").unwrap();

        let state = tmp.path().join("state");
        let script = bin.join("postgres");
        fs::write(
            &script,
            format!(
                "#!/bin/sh\ntrap '' INT QUIT\nsock=''\nwhile [ $# -gt 0 ]; do\n  if [ \"$1\" = \"-k\" ]; then sock=\"$2\"; shift 2; else shift; fi\ndone\nsleep 60 &\nsub=$!\nprintf '%s\\n%s\\n%s\\n' \"$$\" \"$sub\" \"$sock\" > \"{0}.tmp\"\nmv \"{0}.tmp\" \"{0}\"\nwait\n",
                state.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();

        let started = Instant::now();
        let timeouts = Timeouts {
            startup: Duration::from_secs(2),
            fast_shutdown: Duration::from_millis(150),
            immediate_shutdown: Duration::from_millis(150),
        };
        assert!(Cluster::start_with_timeouts(&bin, &profile, Mode::Joined, timeouts).is_err());
        assert!(started.elapsed() < Duration::from_secs(5));

        let recorded = fs::read_to_string(&state).unwrap();
        let mut lines = recorded.lines();
        let parent_pid: libc::pid_t = lines.next().unwrap().parse().unwrap();
        let child_pid: libc::pid_t = lines.next().unwrap().parse().unwrap();
        let socket_dir = lines.next().unwrap();

        assert!(process_is_gone(parent_pid), "parent {parent_pid} leaked");
        assert!(process_is_gone(child_pid), "subprocess {child_pid} leaked");
        assert!(
            !Path::new(socket_dir).exists(),
            "socket dir {socket_dir} leaked"
        );
        let lock = File::options()
            .write(true)
            .open(profile.join("postgres.lock"))
            .unwrap();
        lock.try_lock().unwrap();
    }

    #[test]
    fn a_dropped_lock_is_free_even_with_a_copy_open() {
        let tmp = hyperidle_domain::temp::TempDir::new().unwrap();
        let file = File::create(tmp.path().join("postgres.lock")).unwrap();
        file.try_lock().unwrap();
        let _copy = file.try_clone().unwrap();
        drop(Lock(file));
        let again = File::open(tmp.path().join("postgres.lock")).unwrap();
        again.try_lock().unwrap();
    }

    #[test]
    fn stop_reports_an_abnormal_exit_and_frees_the_lock_even_with_a_copy_open() {
        let tmp = hyperidle_domain::temp::TempDir::new().unwrap();
        let owner = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(tmp.path().join("postgres.lock"))
            .unwrap();
        owner.try_lock().unwrap();
        // A program another thread is starting has every open file until it runs.
        let _copy = owner.try_clone().unwrap();
        let socket = hyperidle_domain::temp::TempDir::new_in(tmp.path()).unwrap();
        let mut child = Command::new("/bin/sh")
            .args(["-c", "exit 7"])
            .process_group(0)
            .stdin(Stdio::null())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while child.try_wait().unwrap().is_none() {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(10));
        }
        let cluster = Cluster {
            child,
            _socket: socket,
            _owner: Lock(owner),
            data: tmp.path().join("postgres"),
            config: Config::new(),
            mode: Mode::Joined,
            timeouts: Timeouts::default(),
        };
        assert!(cluster.stop().is_err());
        let lock = File::open(tmp.path().join("postgres.lock")).unwrap();
        lock.try_lock().unwrap();
    }
}
