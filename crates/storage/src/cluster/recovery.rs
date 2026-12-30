use super::*;
use hyperidle_pg::blocking::error::SqlState;
use std::{
    io::{ErrorKind, Seek, Write},
    os::unix::fs::{FileTypeExt, MetadataExt},
};

// The host lock has been acquired. A previous host may have died without
// running Drop. Only stop a verified PG18 reached through our recorded private socket.
pub(super) fn prepare(data: &Path, mut owner: &File, next: &Path) -> Result<()> {
    let pid_file = data.join("postmaster.pid");
    if pid_file.try_exists()? {
        let previous = std::io::read_to_string(&mut owner)?;
        if let Some(suffix) = previous.strip_prefix("/tmp/hi-pg-")
            && !suffix.is_empty()
            && suffix.bytes().all(|b| b.is_ascii_alphanumeric())
        {
            let dir = Path::new(&previous);
            if dir != next && verify_private_dir(dir)? {
                recover_socket(dir, data, &pid_file)?;
            }
        }
    }
    owner.rewind()?;
    owner.set_len(0)?;
    owner.write_all(next.as_os_str().as_encoded_bytes())?;
    owner.sync_all()?;
    Ok(())
}

fn verify_private_dir(dir: &Path) -> Result<bool> {
    let meta = match fs::symlink_metadata(dir) {
        Ok(meta) => meta,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.into()),
    };
    let euid = unsafe { libc::geteuid() };
    if !meta.file_type().is_dir() || meta.uid() != euid || (meta.mode() & 0o077) != 0 {
        return Err("previous socket directory is not privately owned".into());
    }
    Ok(true)
}

fn recover_socket(dir: &Path, data: &Path, pid_file: &Path) -> Result<()> {
    let sock = dir.join(".s.PGSQL.5432");
    match fs::symlink_metadata(&sock) {
        Ok(meta) if meta.file_type().is_socket() => {}
        Ok(_) => return Err("previous socket path is not a unix socket".into()),
        Err(e) if e.kind() == ErrorKind::NotFound => {
            cleanup_socket_dir(dir);
            return Ok(());
        }
        Err(e) => return Err(e.into()),
    }
    let Some(mut db) = connect_previous(dir)? else {
        cleanup_socket_dir(dir);
        return Ok(());
    };
    let row = db.query_one(
        "SELECT current_setting('data_directory'), \
                current_setting('unix_socket_directories'), \
                current_setting('listen_addresses'), \
                current_setting('port'), \
                current_setting('server_version_num')::int, \
                pg_backend_pid(), \
                trunc(extract(epoch from pg_postmaster_start_time()))::bigint",
        &[],
    )?;
    let current_data: String = row.try_get(0)?;
    let socket_dirs: String = row.try_get(1)?;
    let listen_addresses: String = row.try_get(2)?;
    let port: String = row.try_get(3)?;
    let version: i32 = row.try_get(4)?;
    let backend_pid: i32 = row.try_get(5)?;
    let start_time: i64 = row.try_get(6)?;
    let canonical_data = fs::canonicalize(data)?;
    let postmaster_pid = parent_pid(backend_pid)?;
    let pid_text = fs::read_to_string(pid_file)?;
    let mut lines = pid_text.lines();
    let pid_matches = lines.next().and_then(|s| s.parse::<i32>().ok()) == Some(postmaster_pid)
        && lines.next().and_then(|s| fs::canonicalize(s).ok()) == Some(canonical_data.clone())
        && lines
            .next()
            .and_then(|s| s.parse::<i64>().ok())
            .is_some_and(|t| t.abs_diff(start_time) <= 2)
        && lines.next() == Some("5432")
        && lines.next() == dir.to_str();
    if !(180_000..190_000).contains(&version)
        || postmaster_pid <= 1
        || !listen_addresses.is_empty()
        || port != "5432"
        || socket_dirs != dir.to_str().unwrap_or("")
        || fs::canonicalize(current_data)? != canonical_data
        || !pid_matches
    {
        return Err("running server does not match this profile".into());
    }
    // Signal the verified parent directly instead of trusting the PID file alone.
    if unsafe { libc::kill(postmaster_pid, libc::SIGINT) } != 0 {
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() != Some(libc::ESRCH) {
            return Err(err.into());
        }
    }
    drop(db);
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let pid_gone = !pid_file.try_exists()?;
        let proc_gone = unsafe { libc::kill(postmaster_pid, 0) } != 0;
        if pid_gone && proc_gone {
            break;
        }
        if Instant::now() >= deadline {
            return Err("previous server failed to stop".into());
        }
        thread::sleep(Duration::from_millis(25));
    }
    cleanup_socket_dir(dir);
    Ok(())
}

fn connect_previous(dir: &Path) -> Result<Option<Client>> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match Config::new()
            .host_path(dir)
            .port(5432)
            .user("hyperidle")
            .dbname("postgres")
            .connect_timeout(Duration::from_secs(2))
            .connect()
        {
            Ok(db) => return Ok(Some(db)),
            Err(e) if is_stale_socket(&e) => return Ok(None),
            Err(e)
                if e.code() == Some(&SqlState::CANNOT_CONNECT_NOW) && Instant::now() < deadline =>
            {
                thread::sleep(Duration::from_millis(25));
            }
            Err(e) => return Err(e.into()),
        }
    }
}

fn is_stale_socket(err: &hyperidle_pg::blocking::Error) -> bool {
    let mut source = err.source();
    while let Some(cause) = source {
        if let Some(io) = cause.downcast_ref::<std::io::Error>() {
            return matches!(
                io.kind(),
                ErrorKind::ConnectionRefused | ErrorKind::NotFound
            );
        }
        source = cause.source();
    }
    false
}

fn cleanup_socket_dir(dir: &Path) {
    let _ = fs::remove_file(dir.join(".s.PGSQL.5432"));
    let _ = fs::remove_file(dir.join(".s.PGSQL.5432.lock"));
    let _ = fs::remove_dir(dir);
}

#[cfg(target_os = "macos")]
fn parent_pid(pid: i32) -> Result<i32> {
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    let got =
        unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&raw mut info).cast(), size) };
    if got != size || info.pbi_uid != unsafe { libc::geteuid() } {
        return Err("could not inspect backend process".into());
    }
    Ok(i32::try_from(info.pbi_ppid)?)
}

#[cfg(target_os = "linux")]
fn parent_pid(pid: i32) -> Result<i32> {
    if fs::metadata(format!("/proc/{pid}"))?.uid() != unsafe { libc::geteuid() } {
        return Err("could not inspect backend process".into());
    }
    let stat = fs::read_to_string(format!("/proc/{pid}/stat"))?;
    let rest = stat.rsplit_once(')').ok_or("malformed /proc stat")?.1;
    let ppid = rest
        .split_whitespace()
        .nth(1)
        .ok_or("missing ppid in /proc stat")?
        .parse()?;
    Ok(ppid)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn parent_pid(pid: i32) -> Result<i32> {
    let out = Command::new("ps")
        .args(["-o", "ppid=", "-p", &pid.to_string()])
        .output()?;
    if !out.status.success() {
        return Err("could not inspect backend process".into());
    }
    Ok(String::from_utf8(out.stdout)?.trim().parse()?)
}
