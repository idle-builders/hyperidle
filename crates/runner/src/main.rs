//! Local runner for a migrated profile. File descriptor 3 belongs to the native parent.
use hyperidle_runner::worker::{Error, Worker};
use std::{
    env,
    io::{self, Write},
    net::{IpAddr, SocketAddr},
    path::PathBuf,
    time::Duration,
};
use tokio::signal::unix::{SignalKind, signal};
use tokio_postgres::config::{Host, SslMode};

fn required(name: &'static str) -> Result<String, &'static str> {
    env::var(name)
        .ok()
        .filter(|s| !s.trim().is_empty())
        .ok_or(name)
}
fn main() -> Result<(), &'static str> {
    // The host transfers fd 3 at exec. Take it before runtime initialization.
    let parent = unsafe { hyperidle_storage::parent_pipe()? };
    let key = required("HYPERIDLE_API_KEY")?;
    let root = PathBuf::from(
        env::var_os("HYPERIDLE_SPACES_DIR")
            .filter(|s| !s.is_empty())
            .ok_or("Missing HYPERIDLE_SPACES_DIR")?,
    );
    let addr = required("HYPERIDLE_SERVER_URL")?
        .strip_prefix("http://")
        .and_then(|s| s.trim_end_matches('/').parse::<SocketAddr>().ok())
        .filter(|a| a.ip().is_loopback() && a.port() != 0)
        .ok_or("Expected a loopback HYPERIDLE_SERVER_URL")?;
    let url = required("DATABASE_URL")?;
    let cfg = url
        .parse::<tokio_postgres::Config>()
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
    let mut worker = Worker::open(&url, addr, &key, &root).map_err(|e| match e {
        Error::Busy => "Runner already active",
        _ => "Runner unavailable",
    })?;
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| "Cannot start signal handler")?;
    let (mut term, mut interrupt) = {
        let _enter = rt.enter();
        (
            signal(SignalKind::terminate()).map_err(|_| "SIGTERM")?,
            signal(SignalKind::interrupt()).map_err(|_| "SIGINT")?,
        )
    };
    let stop = tokio_util::sync::CancellationToken::new();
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
    loop {
        if stop.is_cancelled() {
            break;
        }
        let wait = worker
            .idle_seconds()
            .map_err(|_| "Runner storage unavailable")?;
        if rt.block_on(async {
            tokio::select! {
                biased;
                _ = term.recv() => true,
                _ = interrupt.recv() => true,
                _ = stop.cancelled() => true,
                _ = wake.notified() => false,
                _ = tokio::time::sleep(Duration::from_secs(wait)) => false,
            }
        }) {
            break;
        }
        match worker.tick() {
            Ok(()) | Err(Error::Unavailable) => {}
            Err(_) => {
                let _ = worker.shutdown();
                return Err("Runner stopped unexpectedly");
            }
        }
    }
    worker.shutdown().map_err(|_| "Runner shutdown failed")
}
