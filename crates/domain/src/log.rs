//! The shape of a log line, as the old app wrote it. What goes to stderr ends up in the
//! workspace's log file; a line that cannot be written is dropped.
use serde_json::Value;
use std::io::{Write, stderr};
use time::{
    OffsetDateTime, UtcOffset,
    format_description::well_known::{
        Iso8601,
        iso8601::{Config, TimePrecision},
    },
};

/// ISO 8601 in UTC with milliseconds.
pub fn timestamp(at: OffsetDateTime) -> String {
    const CONFIG: u128 = Config::DEFAULT
        .set_time_precision(TimePrecision::Second {
            decimal_digits: std::num::NonZeroU8::new(3),
        })
        .encode();
    at.to_offset(UtcOffset::UTC)
        .format(&Iso8601::<CONFIG>)
        .expect("UTC timestamp")
}

/// `<time> <LEVEL> [<pkg>] <message> <extras>`. `Value::Null` means no extras.
pub fn line(level: &str, pkg: &str, message: &str, extra: &Value) -> String {
    let at = timestamp(OffsetDateTime::now_utc());
    with_extras(format!("{at} {level} [{pkg}] {message}"), extra)
}

fn with_extras(line: String, extra: &Value) -> String {
    match extra {
        Value::Null => line,
        extra => format!("{line} {extra}"),
    }
}

/// Writes a whole line to stderr in a single write so concurrent processes stay intact.
pub fn write(mut line: String) {
    // Not eprintln!, which panics when stderr is gone.
    line.push('\n');
    let _ = stderr().write_all(line.as_bytes());
}

pub fn info(pkg: &str, message: &str, extra: Value) {
    write(line("INFO", pkg, message, &extra));
}

pub fn warn(pkg: &str, message: &str, extra: Value) {
    write(line("WARN", pkg, message, &extra));
}

pub fn error(pkg: &str, message: &str, extra: Value) {
    write(line("ERROR", pkg, message, &extra));
}

#[cfg(unix)]
static ORIGINAL_STDERR: std::sync::OnceLock<Option<std::os::fd::OwnedFd>> =
    std::sync::OnceLock::new();

/// Sends this process's stderr, and so its children's, to `writer`, a process that writes the
/// workspace's log. A log that cannot be set up never stops anything: stderr stays where it was.
#[cfg(unix)]
pub fn take_stderr(writer: &mut std::process::Command) {
    use std::os::{
        fd::{AsFd, AsRawFd},
        unix::process::CommandExt,
    };
    use std::process::Stdio;
    let spawned = writer
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        // Killing our group must not take the log with it.
        .process_group(0)
        .spawn();
    let Ok(mut log) = spawned else { return };
    if let Some(input) = log.stdin.take() {
        let fd = input.as_raw_fd();
        // SAFETY: fd is an open pipe write end; non-blocking stderr ensures no writer
        // ever blocks if the log process stalls or is stopped.
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        if flags >= 0 {
            let _ = unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) };
        }
        ORIGINAL_STDERR.get_or_init(|| std::io::stderr().as_fd().try_clone_to_owned().ok());
        // SAFETY: both descriptors are open; 2 is replaced in one step.
        unsafe { libc::dup2(fd, libc::STDERR_FILENO) };
    }
    // Reap the log process if it dies while we still run.
    std::thread::spawn(move || {
        let _ = log.wait();
    });
}

/// Puts stderr back where it was before `take_stderr`, so that the log's writer ends.
#[cfg(unix)]
pub fn restore_stderr() {
    use std::os::fd::AsRawFd;
    if let Some(Some(original)) = ORIGINAL_STDERR.get() {
        // SAFETY: both descriptors are open; 2 is replaced in one step.
        unsafe { libc::dup2(original.as_raw_fd(), libc::STDERR_FILENO) };
    }
}

/// The old desktop app's own lines carried no level.
pub fn desktop(message: &str, extra: Value) {
    let at = timestamp(OffsetDateTime::now_utc());
    write(with_extras(format!("{at} [desktop] {message}"), &extra));
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn parts(line: &str) -> (&str, &str) {
        let (at, rest) = line.split_once(' ').unwrap();
        assert_eq!((at.len(), &at[10..11], &at[23..]), (24, "T", "Z"), "{at}");
        (at, rest)
    }

    #[test]
    fn a_line_has_time_level_package_message_and_extras() {
        let made = line(
            "INFO",
            "test",
            "request",
            &json!({"method":"GET","path":"/health"}),
        );
        assert_eq!(
            parts(&made).1,
            r#"INFO [test] request {"method":"GET","path":"/health"}"#
        );
        assert_eq!(
            parts(&line("ERROR", "test", "fail", &Value::Null)).1,
            "ERROR [test] fail"
        );
    }

    #[test]
    fn a_time_is_utc_with_milliseconds() {
        let at = OffsetDateTime::from_unix_timestamp(1_767_575_400).unwrap();
        assert_eq!(timestamp(at), "2026-01-05T01:10:00.000Z");
    }

    #[test]
    fn warn_and_desktop_lines_match_old_shape() {
        assert_eq!(
            parts(&line("WARN", "runner", "retrying", &json!({"status": 503}))).1,
            r#"WARN [runner] retrying {"status":503}"#
        );
        let at = timestamp(OffsetDateTime::from_unix_timestamp(1_767_575_400).unwrap());
        assert_eq!(
            with_extras(format!("{at} [desktop] startApp"), &json!({"port": 1})),
            r#"2026-01-05T01:10:00.000Z [desktop] startApp {"port":1}"#
        );
        assert_eq!(
            with_extras(format!("{at} [desktop] boot"), &Value::Null),
            "2026-01-05T01:10:00.000Z [desktop] boot"
        );
    }

    #[cfg(unix)]
    #[test]
    fn take_and_restore_stderr_ends_writer_and_missing_writer_leaves_stderr_alone() {
        use std::process::{Command, Stdio};
        use std::time::{Duration, Instant};

        if let Ok(mode) = std::env::var("HI_LOG_CHILD") {
            let out = std::env::var("HI_LOG_OUT").unwrap();
            let pid_file = std::env::var("HI_LOG_PID").unwrap();
            if mode == "missing" {
                take_stderr(&mut Command::new("/nonexistent/hyperidle-log-writer"));
                write("kept-original".into());
                return;
            }
            let mut cmd = Command::new("/bin/sh");
            cmd.args(["-c", &format!("echo $$ > \"{pid_file}\"; cat >> \"{out}\"")]);
            take_stderr(&mut cmd);
            write("to-writer".into());
            let deadline = Instant::now() + Duration::from_secs(5);
            while !std::fs::read_to_string(&out)
                .unwrap_or_default()
                .contains("to-writer")
            {
                assert!(Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(10));
            }
            restore_stderr();
            write("back-to-original".into());
            let writer_pid: libc::pid_t = std::fs::read_to_string(&pid_file)
                .unwrap()
                .trim()
                .parse()
                .unwrap();
            let deadline = Instant::now() + Duration::from_secs(5);
            while unsafe { libc::kill(writer_pid, 0) } == 0 {
                assert!(
                    Instant::now() < deadline,
                    "log writer {writer_pid} stayed alive"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
            return;
        }

        let dir = std::env::temp_dir().join(format!("hi-log-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("written.log");
        let pid_file = dir.join("writer.pid");

        let run_child = |mode: &str| {
            Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "log::tests::take_and_restore_stderr_ends_writer_and_missing_writer_leaves_stderr_alone",
                    "--nocapture",
                ])
                .env("HI_LOG_CHILD", mode)
                .env("HI_LOG_OUT", &out)
                .env("HI_LOG_PID", &pid_file)
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .output()
                .unwrap()
        };

        let missing = run_child("missing");
        assert!(missing.status.success());
        assert!(String::from_utf8_lossy(&missing.stderr).contains("kept-original"));

        let switched = run_child("switch");
        assert!(switched.status.success());
        let stderr = String::from_utf8_lossy(&switched.stderr);
        assert!(!stderr.contains("to-writer"), "{stderr}");
        assert!(stderr.contains("back-to-original"), "{stderr}");
        let log_file = std::fs::read_to_string(&out).unwrap();
        assert!(log_file.contains("to-writer"), "{log_file}");
        assert!(!log_file.contains("back-to-original"), "{log_file}");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
