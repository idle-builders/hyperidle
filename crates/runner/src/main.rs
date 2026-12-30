//! Local runner for a migrated profile. File descriptor 3 belongs to the native parent.
use hyperidle_pg::config::{Host, SslMode};
use hyperidle_runner::worker::{Error, Worker};
use std::{
    env,
    io::{self, Write},
    net::IpAddr,
    path::PathBuf,
};
use tokio::signal::unix::{SignalKind, signal};

fn required(name: &'static str) -> Result<String, &'static str> {
    env::var(name)
        .ok()
        .filter(|s| !s.trim().is_empty())
        .ok_or(name)
}

fn control_socket(
    has_parent: bool,
) -> Result<Option<std::os::unix::net::UnixDatagram>, &'static str> {
    use std::os::fd::{AsFd, AsRawFd};
    let Some(v) = env::var_os("HYPERIDLE_CONTROL") else {
        return Ok(None);
    };
    if v != "stdin" || !has_parent {
        return Err("Invalid HYPERIDLE_CONTROL");
    }
    unsafe {
        let mut stat: libc::stat = std::mem::zeroed();
        if libc::fstat(0, &mut stat) != 0 || (stat.st_mode & libc::S_IFMT) != libc::S_IFSOCK {
            return Err("Invalid HYPERIDLE_CONTROL");
        }
        let mut kind: libc::c_int = 0;
        let mut kind_len = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
        if libc::getsockopt(
            0,
            libc::SOL_SOCKET,
            libc::SO_TYPE,
            (&raw mut kind).cast(),
            &mut kind_len,
        ) != 0
            || kind != libc::SOCK_DGRAM
        {
            return Err("Invalid HYPERIDLE_CONTROL");
        }
        let mut peer: libc::sockaddr_storage = std::mem::zeroed();
        let mut peer_len = std::mem::size_of::<libc::sockaddr_storage>() as libc::socklen_t;
        if libc::getpeername(0, (&raw mut peer).cast(), &mut peer_len) != 0
            || libc::c_int::from(peer.ss_family) != libc::AF_UNIX
        {
            return Err("Invalid HYPERIDLE_CONTROL");
        }
    }
    let fd = io::stdin()
        .as_fd()
        .try_clone_to_owned()
        .map_err(|_| "Control socket unavailable")?;
    let null = std::fs::File::open("/dev/null").map_err(|_| "Control socket unavailable")?;
    if unsafe { libc::dup2(null.as_raw_fd(), 0) } < 0 {
        return Err("Control socket unavailable");
    }
    let socket = std::os::unix::net::UnixDatagram::from(fd);
    socket
        .set_nonblocking(true)
        .map_err(|_| "Invalid control channel")?;
    Ok(Some(socket))
}

fn main() -> Result<(), &'static str> {
    // SAFETY: nothing has started a thread yet.
    unsafe { hyperidle_pg::forget_environment() };
    // The host transfers fd 3 at exec. Take it before runtime initialization.
    let parent = unsafe { hyperidle_storage::parent_pipe()? };
    let control_std = control_socket(parent.is_some())?;
    let key = required("HYPERIDLE_API_KEY")?;
    let root = PathBuf::from(
        env::var_os("HYPERIDLE_SPACES_DIR")
            .filter(|s| !s.is_empty())
            .ok_or("Missing HYPERIDLE_SPACES_DIR")?,
    );
    let addr = hyperidle_runner::Server::parse(&required("HYPERIDLE_SERVER_URL")?)
        .ok_or("Expected HTTPS or local HYPERIDLE_SERVER_URL")?;
    let server = addr.clone();
    // Without a version of its own the runner does not ask for the server's.
    let version = required("HYPERIDLE_VERSION")
        .ok()
        .map(|v| v.trim().to_owned());
    let url = required("DATABASE_URL")?;
    hyperidle_pg::load().map_err(|why| {
        hyperidle_domain::log::error("runner", &why, serde_json::Value::Null);
        "Runner unavailable"
    })?;
    let cfg = url
        .parse::<hyperidle_pg::Config>()
        .map_err(|_| "Invalid DATABASE_URL")?;
    if (cfg.get_hosts().is_empty() && cfg.get_hostaddrs().is_empty())
        || cfg.get_hosts().iter().any(|host| match host {
            Host::Tcp(name) => !name.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback()),
            Host::Unix(_) => false,
        })
        || cfg.get_hostaddrs().iter().any(|ip| !ip.is_loopback())
        || cfg.get_ssl_mode() == SslMode::Require
    {
        return Err("Expected local DATABASE_URL");
    }
    hyperidle_runner::shell_path::enrich();
    let mut worker = Worker::open(&url, addr, &key, &root).map_err(|e| match e {
        Error::Busy => "Runner already active",
        _ => "Runner unavailable",
    })?;
    let rt = worker.handle();
    let (mut term, mut interrupt, mut lost) = {
        let _enter = rt.enter();
        (
            signal(SignalKind::terminate()).map_err(|_| "SIGTERM")?,
            signal(SignalKind::interrupt()).map_err(|_| "SIGINT")?,
            signal(SignalKind::user_defined1()).map_err(|_| "SIGUSR1")?,
        )
    };
    let control = match control_std {
        None => None,
        Some(socket) => {
            let _guard = rt.enter();
            Some(tokio::net::UnixDatagram::from_std(socket).map_err(|_| "Control unavailable")?)
        }
    };
    let stop = hyperidle_runner::CancellationToken::new();
    if let Some(mut pipe) = parent {
        let done = stop.clone();
        std::thread::spawn(move || {
            let _ = io::copy(&mut pipe, &mut io::sink());
            done.cancel()
        });
    }
    let mut out = io::stdout().lock();
    writeln!(out, "ready")
        .and_then(|_| out.flush())
        .map_err(|_| "Runner readiness failed")?;
    drop(out);
    let wake = worker.wakeup();
    wake.notify_one();
    let outdated = async {
        match &version {
            Some(version) => hyperidle_runner::outdated(&server, version).await,
            None => None,
        }
    };
    tokio::pin!(outdated);
    // No agent runs before this is known.
    let mut checked = version.is_none();
    enum Event {
        Stop,
        /// The server's version is known, with what to say if this runner does not fit it.
        Checked(Option<String>),
        /// The host lost the server or database and is about to restart everything.
        Lost,
        Tick,
        Control(io::Result<usize>),
    }
    loop {
        if stop.is_cancelled() {
            break;
        }
        worker.keep_awake();
        let wait = worker
            .idle_wait()
            .map_err(|_| "Runner storage unavailable")?;
        let mut buf = [0; 8192];
        let request = async {
            match &control {
                Some(channel) => channel.recv(&mut buf).await,
                None => std::future::pending().await,
            }
        };
        let event = rt.block_on(async {
            tokio::select! {
                biased;
                _ = lost.recv() => Event::Lost,
                _ = term.recv() => Event::Stop,
                _ = interrupt.recv() => Event::Stop,
                _ = stop.cancelled() => Event::Stop,
                words = &mut outdated, if !checked => Event::Checked(words),
                _ = wake.notified(), if checked => Event::Tick,
                _ = std::future::ready(()), if checked && wait.is_zero() => Event::Tick,
                n = request => Event::Control(n),
                _ = tokio::time::sleep(wait), if checked => Event::Tick,
            }
        });
        match event {
            Event::Stop => break,
            Event::Checked(Some(words)) => {
                hyperidle_domain::log::warn(
                    "runner.entry",
                    "runner stopped: version mismatch",
                    serde_json::json!({"error": words}),
                );
                hyperidle_runner::must_update(&words);
                drop(worker);
                std::process::exit(hyperidle_storage::OUTDATED_EXIT);
            }
            Event::Checked(None) => {
                checked = true;
                continue;
            }
            Event::Lost => {
                // Not a deliberate stop: the next start ends the run as lost.
                drop(worker);
                return Err("Workspace services stopped");
            }
            Event::Control(Ok(n)) => {
                if let Some(channel) = &control {
                    let reply =
                        worker.control(serde_json::from_slice(&buf[..n]).unwrap_or_default());
                    let bytes = reply.to_string();
                    if bytes.len() > 128 * 1024 || channel.try_send(bytes.as_bytes()).is_err() {
                        let error = serde_json::json!({"type":"error","reqId":reply["reqId"]});
                        let _ = channel.try_send(error.to_string().as_bytes());
                    }
                }
                continue;
            }
            Event::Control(Err(_)) => continue,
            Event::Tick => {}
        }
        match worker.tick() {
            Ok(()) | Err(Error::Unavailable) => {}
            Err(Error::Revoked) => {
                if worker.shutdown().is_err() {
                    hyperidle_domain::log::error(
                        "runner.entry",
                        "runner stop error",
                        serde_json::Value::Null,
                    );
                }
                std::process::exit(hyperidle_storage::REVOKED_EXIT);
            }
            Err(_) => {
                // As for Event::Lost.
                drop(worker);
                return Err("Runner stopped unexpectedly");
            }
        }
    }
    if !checked {
        // No agent ran, and a server that may not fit gets no reports.
        return Ok(());
    }
    worker.shutdown().map_err(|_| "Runner shutdown failed")
}
