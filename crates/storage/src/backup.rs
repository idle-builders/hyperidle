//! Hourly copies of a local workspace's database, beside its folder. Each copy is a folder
//! PostgreSQL starts from, made with its low-level base backup, so nobody waits for it.
use postgres::{Config, NoTls};
use std::{
    collections::HashMap,
    error::Error,
    ffi::OsStr,
    fs::{self, DirBuilder, OpenOptions},
    io::{self, ErrorKind, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, RecvTimeoutError},
    },
    thread::{self, JoinHandle},
};
use time::{Date, Duration, Month, OffsetDateTime, PrimitiveDateTime, Time};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

const KEEP_NEWEST: usize = 3;
const KEEP_DAYS: i64 = 7;
const HOUR: Duration = Duration::HOUR;
/// Wake periodically so returning from multi-hour sleep catches overdue backups promptly.
const WAIT_SLICE: Duration = Duration::MINUTE;
/// PostgreSQL empties or remakes what is in these when it starts.
const LEFT_EMPTY: [&str; 8] = [
    "pg_wal",
    "pg_replslot",
    "pg_dynshmem",
    "pg_notify",
    "pg_serial",
    "pg_snapshots",
    "pg_stat_tmp",
    "pg_subtrans",
];
/// Top-level transient/control files excluded by PostgreSQL's basebackup.c.
const EXCLUDED_TOP_FILES: [&str; 7] = [
    "postmaster.pid",
    "postmaster.opts",
    "postgresql.auto.conf.tmp",
    "current_logfiles.tmp",
    "backup_label",
    "tablespace_map",
    "backup_manifest",
];

/// Ends a copy early once told to stop.
fn go_on(stop: &AtomicBool) -> Result<()> {
    if stop.load(Ordering::Relaxed) {
        return Err("Backup stopped".into());
    }
    Ok(())
}

/// Backs up until dropped. Dropping gives up a copy that is running and leaves nothing of it.
pub struct Backups {
    stopping: Arc<AtomicBool>,
    wake: Option<mpsc::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Backups {
    pub(crate) fn start(
        config: Config,
        data: PathBuf,
        mut failed: impl FnMut(String) + Send + 'static,
    ) -> Self {
        let stopping = Arc::new(AtomicBool::new(false));
        let stop = stopping.clone();
        let (wake, stopped) = mpsc::channel::<()>();
        let thread = thread::spawn(move || {
            every_hour(
                OffsetDateTime::now_utc,
                |wait| sleep_until(&stopped, wait, WAIT_SLICE, OffsetDateTime::now_utc),
                || list(&data, "").last().and_then(|path| made_at(&data, path)),
                || {
                    remove_unfinished(&data)?;
                    back_up(&config, &data, &stop, &mut |_| {})?;
                    prune(&data, OffsetDateTime::now_utc())
                },
                |error| {
                    if go_on(&stop).is_ok() {
                        failed(explain(&*error));
                    }
                },
            );
        });
        Self {
            stopping,
            wake: Some(wake),
            thread: Some(thread),
        }
    }
}

impl Drop for Backups {
    fn drop(&mut self) {
        self.stopping.store(true, Ordering::Relaxed);
        self.wake.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn sleep_until(
    stopped: &mpsc::Receiver<()>,
    wait: Duration,
    max_slice: Duration,
    now: impl Fn() -> OffsetDateTime,
) -> bool {
    let mut left = wait.max(Duration::ZERO);
    let target = now() + left;
    while left > Duration::ZERO {
        let slice = left.min(max_slice);
        match stopped.recv_timeout(slice.unsigned_abs()) {
            Err(RecvTimeoutError::Timeout) => {}
            Ok(()) | Err(RecvTimeoutError::Disconnected) => return false,
        }
        left -= slice;
        if now() >= target {
            break;
        }
    }
    !matches!(
        stopped.try_recv(),
        Ok(()) | Err(mpsc::TryRecvError::Disconnected)
    )
}

fn explain(error: &(dyn Error + 'static)) -> String {
    let mut text = error.to_string();
    let mut next = error.source();
    while let Some(cause) = next {
        text = format!("{text}: {cause}");
        next = cause.source();
    }
    text
}

/// At start and then an hour after the newest copy, never waiting more than an hour at a time;
/// an hour later after a failure. `wait` answers false to stop.
fn every_hour(
    now: impl Fn() -> OffsetDateTime,
    mut wait: impl FnMut(Duration) -> bool,
    newest: impl Fn() -> Option<OffsetDateTime>,
    mut back_up: impl FnMut() -> Result<()>,
    mut failed: impl FnMut(Box<dyn Error>),
) {
    let mut delay = Duration::ZERO;
    while wait(delay) {
        let at = now();
        if let Some(due) = newest().map(|made| made + HOUR).filter(|due| *due > at) {
            delay = (due - at).min(HOUR);
            continue;
        }
        if let Err(error) = back_up() {
            failed(error);
        }
        delay = HOUR;
    }
}

fn day(at: Date) -> String {
    format!("{:04}{:02}{:02}", at.year(), u8::from(at.month()), at.day())
}

/// `YYYYMMDDTHHMMSSmmm` in UTC.
fn stamp(at: OffsetDateTime) -> String {
    let at = at.to_offset(time::UtcOffset::UTC);
    format!(
        "{}T{:02}{:02}{:02}{:03}",
        day(at.date()),
        at.hour(),
        at.minute(),
        at.second(),
        at.millisecond()
    )
}

fn prefix(data: &Path) -> String {
    let name = data.file_name().unwrap_or_default().to_string_lossy();
    format!("{name}-backup-")
}

/// A stamp, a dash and six letters or digits.
fn is_backup(rest: &str) -> bool {
    rest.len() == 25
        && rest.bytes().enumerate().all(|(i, b)| match i {
            8 => b == b'T',
            18 => b == b'-',
            19.. => b.is_ascii_alphanumeric(),
            _ => b.is_ascii_digit(),
        })
}

/// The finished copies of `data`, oldest first; with `hidden` as ".", the unfinished ones.
fn list(data: &Path, hidden: &str) -> Vec<PathBuf> {
    let prefix = format!("{hidden}{}", prefix(data));
    let Some(Ok(entries)) = data.parent().map(fs::read_dir) else {
        return vec![];
    };
    let mut found: Vec<_> = entries
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter(|entry| {
            entry
                .file_name()
                .to_str()
                .and_then(|name| name.strip_prefix(&prefix))
                .is_some_and(is_backup)
        })
        .map(|entry| entry.path())
        .collect();
    found.sort();
    found
}

/// The newest finished copy of the data directory `data`.
pub fn latest(data: &Path) -> Option<PathBuf> {
    list(data, "").pop()
}

/// The stamp in a finished copy's name.
fn stamp_of(data: &Path, backup: &Path) -> String {
    let name = backup.file_name().unwrap_or_default().to_string_lossy();
    name[prefix(data).len()..][..18].to_owned()
}

fn made_at(data: &Path, backup: &Path) -> Option<OffsetDateTime> {
    let stamp = stamp_of(data, backup);
    let number = |from: usize, to: usize| stamp[from..to].parse::<u16>().ok();
    let date = Date::from_calendar_date(
        number(0, 4)?.into(),
        Month::try_from(number(4, 6)? as u8).ok()?,
        number(6, 8)? as u8,
    )
    .ok()?;
    let time = Time::from_hms_milli(
        number(9, 11)? as u8,
        number(11, 13)? as u8,
        number(13, 15)? as u8,
        number(15, 18)?,
    )
    .ok()?;
    Some(PrimitiveDateTime::new(date, time).assume_utc())
}

/// Keeps the three newest copies and the newest of each of the last seven UTC days.
fn prune(data: &Path, now: OffsetDateTime) -> Result<()> {
    let all = list(data, "");
    let today = now.to_offset(time::UtcOffset::UTC).date();
    let days = day(today - Duration::days(KEEP_DAYS - 1))..=day(today);
    // Oldest first, so a day's later copy takes the place of an earlier one.
    let newest_of_day: HashMap<_, _> = all
        .iter()
        .map(|path| (stamp_of(data, path)[..8].to_owned(), path))
        .filter(|(day, _)| days.contains(day))
        .collect();
    for path in &all[..all.len().saturating_sub(KEEP_NEWEST)] {
        if !newest_of_day.values().any(|kept| *kept == path) {
            fs::remove_dir_all(path)?;
        }
    }
    Ok(())
}

/// What a crash left of an earlier attempt.
fn remove_unfinished(data: &Path) -> Result<()> {
    for path in list(data, ".") {
        fs::remove_dir_all(path)?;
    }
    Ok(())
}

/// A file or folder can go while the database is being copied; replaying the WAL accounts for it.
fn unless_gone<T>(result: io::Result<T>) -> io::Result<()> {
    match result {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

fn folder(path: &Path) -> io::Result<()> {
    DirBuilder::new().mode(0o700).create(path)
}

/// Copies what a restore needs, except the WAL and `pg_control`. On APFS files are cloned.
fn copy_data(
    root: &Path,
    from: &Path,
    to: &Path,
    top: bool,
    stop: &AtomicBool,
    copied: &mut dyn FnMut(&Path),
) -> Result<()> {
    go_on(stop)?;
    folder(to)?;
    let in_global = from == root.join("global");
    for entry in fs::read_dir(from)? {
        go_on(stop)?;
        let entry = entry?;
        let name = entry.file_name();
        let text = name.to_string_lossy();
        if text.starts_with("pgsql_tmp")
            || text.starts_with("pg_internal.init")
            || text == ".DS_Store"
            || (top && EXCLUDED_TOP_FILES.contains(&&*text))
            || (in_global && text == "pg_control")
        {
            continue;
        }
        let (source, target) = (entry.path(), to.join(&name));
        let kind = match entry.file_type() {
            Ok(kind) => kind,
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            Err(e) => return Err(e.into()),
        };
        if top && LEFT_EMPTY.contains(&&*text) {
            folder(&target)?;
            if text == "pg_wal" {
                folder(&target.join("archive_status"))?;
                folder(&target.join("summaries"))?;
            }
        } else if kind.is_dir() {
            match copy_data(root, &source, &target, false, stop, copied) {
                Ok(()) => {}
                Err(e)
                    if e.downcast_ref::<io::Error>()
                        .is_some_and(|io| io.kind() == ErrorKind::NotFound) => {}
                Err(e) => return Err(e),
            }
        } else if kind.is_file() {
            unless_gone(fs::copy(&source, &target))?;
            copied(&source);
        }
    }
    Ok(())
}

fn write_private(path: &Path, content: &str) -> io::Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(content.as_bytes())
}

/// Makes one copy. `copied` hears of each data file as it is taken.
fn back_up(
    config: &Config,
    data: &Path,
    stop: &AtomicBool,
    copied: &mut dyn FnMut(&Path),
) -> Result<PathBuf> {
    go_on(stop)?;
    let parent = data.parent().ok_or("No folder beside the database")?;
    let staging = tempfile::Builder::new()
        .prefix(&format!(
            ".{}{}-",
            prefix(data),
            stamp(OffsetDateTime::now_utc())
        ))
        .rand_bytes(6)
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(parent)?;
    let finished = parent.join(
        staging
            .path()
            .file_name()
            .and_then(OsStr::to_str)
            .and_then(|name| name.strip_prefix('.'))
            .ok_or("Unexpected backup name")?,
    );
    let source = fs::canonicalize(data)?;
    let copy = staging.path().join("data");

    let mut db = config.clone().dbname("postgres").connect(NoTls)?;
    // Holds on to the WAL the copy needs. It goes when this connection does, as does the backup.
    db.batch_execute(
        "SELECT pg_create_physical_replication_slot('hyperidle_backup_' || pg_backend_pid(), true, true)",
    )?;
    let first: String = db
        .query_one(
            "SELECT pg_walfile_name(pg_backup_start('hyperidle', true))",
            &[],
        )?
        .get(0);
    copy_data(&source, &source, &copy, true, stop, copied)?;
    go_on(stop)?;
    fs::copy(
        source.join("global/pg_control"),
        copy.join("global/pg_control"),
    )?;
    // Switches to a new WAL segment so every segment through `last` is complete on disk.
    let end = db.query_one(
        "SELECT pg_walfile_name(lsn - 1), labelfile, spcmapfile FROM pg_backup_stop(false)",
        &[],
    )?;
    let last: String = end.get(0);
    write_private(&copy.join("backup_label"), end.get(1))?;
    let map: &str = end.get(2);
    if !map.is_empty() {
        write_private(&copy.join("tablespace_map"), map)?;
    }
    for entry in fs::read_dir(source.join("pg_wal"))? {
        go_on(stop)?;
        let entry = entry?;
        let name = entry.file_name();
        let text = name.to_string_lossy();
        let segment = text.len() == 24 && text.bytes().all(|b| b.is_ascii_hexdigit());
        if (segment && *text >= *first && *text <= *last) || text.ends_with(".history") {
            fs::copy(entry.path(), copy.join("pg_wal").join(&name))?;
        }
    }
    if !copy.join("pg_wal").join(&first).is_file() || !copy.join("pg_wal").join(&last).is_file() {
        return Err("Required WAL segment missing from backup".into());
    }
    go_on(stop)?;
    fs::rename(&copy, &finished)?;
    Ok(finished)
}

#[cfg(test)]
mod tests;
