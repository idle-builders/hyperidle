//! The workspace's log file. A process of its own writes it: the host, server, database and
//! runner share its input as their stderr. So none of them waits for the disk or fails on it,
//! and what they say while being stopped or killed still arrives.
use std::{
    env,
    fs::{self, DirBuilder, File},
    io::{self, BufRead, BufReader, Read, Write},
    os::{
        fd::AsRawFd,
        unix::{
            fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
            process::CommandExt,
        },
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
    thread,
};

const NAME: &str = "server.log";
const MAX_BYTES: u64 = 10 * 1024 * 1024;
const MAX_FILES: usize = 3;
/// A longer line is written in pieces.
const PIECE: u64 = 16 * 1024;
/// Pieces kept while the disk is slower than the writers. What does not fit is dropped.
const WAITING: usize = 256;

struct LogFile {
    dir: PathBuf,
    max_bytes: u64,
    max_files: usize,
}

impl LogFile {
    fn copy(&self, number: usize) -> PathBuf {
        self.dir.join(format!("{NAME}.{number}"))
    }

    fn rotate(&self) {
        let _ = fs::remove_file(self.copy(self.max_files));
        for number in (1..self.max_files).rev() {
            let _ = fs::rename(self.copy(number), self.copy(number + 1));
        }
        let _ = fs::rename(self.dir.join(NAME), self.copy(1));
    }

    fn write(&self, bytes: &[u8]) -> io::Result<()> {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.dir)?;
        let path = self.dir.join(NAME);
        let size = fs::symlink_metadata(&path).map_or(0, |meta| meta.len());
        if size > 0 && size + bytes.len() as u64 > self.max_bytes {
            self.rotate();
        }
        let mut file = File::options()
            .create(true)
            .append(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)?;
        let meta = file.metadata()?;
        // SAFETY: geteuid has no preconditions and never fails.
        if !meta.is_file() || meta.uid() != unsafe { libc::geteuid() } {
            return Err(io::Error::other("Not our log file"));
        }
        file.write_all(bytes)
    }

    /// Writes what arrives until every writer has closed its end.
    fn follow(self, input: impl Read) {
        let (keep, kept) = mpsc::sync_channel::<Vec<u8>>(WAITING);
        let writer = thread::spawn(move || {
            for piece in kept {
                let _ = self.write(&piece);
            }
        });
        let mut input = BufReader::new(input);
        loop {
            let mut piece = Vec::new();
            match (&mut input).take(PIECE).read_until(b'\n', &mut piece) {
                Ok(0) => break,
                Ok(_) => drop(keep.try_send(piece)),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        drop(keep);
        let _ = writer.join();
    }
}

/// The whole of the log process.
pub(crate) fn run(dir: PathBuf) {
    // It ends when the last writer has, not before.
    for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
        // SAFETY: ignoring a signal installs no handler.
        unsafe { libc::signal(signal, libc::SIG_IGN) };
    }
    LogFile {
        dir,
        max_bytes: MAX_BYTES,
        max_files: MAX_FILES,
    }
    .follow(io::stdin().lock());
}

/// Sends this process's stderr, and so its children's, to the log in `dir`. A log that cannot
/// be set up never stops the workspace: stderr stays where it was.
pub(crate) fn take_stderr(dir: &Path) {
    let spawned = env::current_exe().and_then(|exe| {
        Command::new(exe)
            .arg("--log")
            .arg(dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            // Killing the host's group must not take the log with it.
            .process_group(0)
            .spawn()
    });
    let Ok(mut log) = spawned else { return };
    if let Some(input) = log.stdin.take() {
        let fd = input.as_raw_fd();
        // SAFETY: fd is an open pipe write end; non-blocking stderr ensures no writer
        // ever blocks if the log process stalls or is stopped.
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        if flags >= 0 {
            let _ = unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) };
        }
        // SAFETY: both descriptors are open; 2 is replaced in one step.
        unsafe { libc::dup2(fd, libc::STDERR_FILENO) };
    }
    // Reap the log child if it dies while the host is still running.
    thread::spawn(move || {
        let _ = log.wait();
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn log(dir: &Path, max_bytes: u64, max_files: usize) -> LogFile {
        LogFile {
            dir: dir.to_owned(),
            max_bytes,
            max_files,
        }
    }

    fn read(path: PathBuf) -> String {
        fs::read_to_string(path).unwrap()
    }

    #[test]
    fn makes_its_private_folder_and_appends_to_server_log() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("nested/logs");
        let log = log(&dir, 100, 3);
        log.write(b"line 1\n").unwrap();
        log.write(b"line 2\n").unwrap();
        assert_eq!(read(dir.join("server.log")), "line 1\nline 2\n");
        assert_eq!(fs::metadata(&dir).unwrap().mode() & 0o777, 0o700);
        let file = fs::metadata(dir.join("server.log")).unwrap();
        assert_eq!(file.mode() & 0o777, 0o600);
    }

    #[test]
    fn rotates_before_a_write_that_would_pass_the_limit() {
        let temp = tempfile::tempdir().unwrap();
        let log = log(temp.path(), 100, 3);
        log.write(&[b'a'; 60]).unwrap();
        log.write(&[b'b'; 40]).unwrap();
        assert!(!temp.path().join("server.log.1").exists(), "100 fits");
        log.write(&[b'c']).unwrap();
        assert_eq!(read(temp.path().join("server.log.1")).len(), 100);
        assert_eq!(read(temp.path().join("server.log")), "c");
    }

    #[test]
    fn keeps_no_more_than_the_given_copies() {
        let temp = tempfile::tempdir().unwrap();
        let log = log(temp.path(), 50, 2);
        for n in 0..5 {
            log.write(format!("{n}{}", "x".repeat(60)).as_bytes())
                .unwrap();
        }
        assert!(read(temp.path().join("server.log")).starts_with('4'));
        assert!(read(temp.path().join("server.log.1")).starts_with('3'));
        assert!(read(temp.path().join("server.log.2")).starts_with('2'));
        assert!(!temp.path().join("server.log.3").exists());
    }

    #[test]
    fn never_writes_through_a_link_or_into_a_locked_folder() {
        let temp = tempfile::tempdir().unwrap();
        let other = temp.path().join("other");
        fs::write(&other, "mine").unwrap();
        let dir = temp.path().join("logs");
        fs::create_dir(&dir).unwrap();
        std::os::unix::fs::symlink(&other, dir.join("server.log")).unwrap();
        assert!(log(&dir, 100, 3).write(b"leak\n").is_err());
        assert_eq!(read(other), "mine");

        fs::remove_file(dir.join("server.log")).unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o500)).unwrap();
        // The log process goes on reading, so no writer ever fails.
        log(&dir, 100, 3).follow(&b"one\ntwo\n"[..]);
        assert!(!dir.join("server.log").exists());
    }

    #[test]
    fn keeps_whole_lines_together_and_splits_endless_ones() {
        let temp = tempfile::tempdir().unwrap();
        let mut said = vec![b'x'; PIECE as usize * 2 + 5];
        said.extend_from_slice(b"\nlast without end");
        log(temp.path(), 1 << 20, 3).follow(&said[..]);
        assert_eq!(fs::read(temp.path().join("server.log")).unwrap(), said);
    }

    #[test]
    fn preserves_non_utf8_bytes_rotates_mid_burst_and_recreates_removed_folder() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("logs");
        let lf = log(&dir, 40, 2);
        let raw = b"bad-\xff-\xfe\n";
        lf.write(raw).unwrap();
        assert_eq!(fs::read(dir.join("server.log")).unwrap(), raw);

        // Removing the folder while running recovers on the next write.
        fs::remove_dir_all(&dir).unwrap();
        let mut burst = Vec::new();
        for i in 0..10 {
            burst.extend_from_slice(format!("burst-{i:02}-12345678901234567890\n").as_bytes());
        }
        log(&dir, 40, 2).follow(&burst[..]);
        assert!(dir.join("server.log").is_file());
        assert!(dir.join("server.log.1").is_file());
        assert!(dir.join("server.log.2").is_file());
        assert!(!dir.join("server.log.3").exists());
    }

    #[test]
    fn concurrent_writers_never_interleave_short_lines_on_shared_pipe() {
        use std::os::fd::FromRawFd;
        let temp = tempfile::tempdir().unwrap();
        let mut fds = [0i32; 2];
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
        let reader = unsafe { File::from_raw_fd(fds[0]) };
        let writer_fd = fds[1];
        let dir = temp.path().to_owned();
        let logger = thread::spawn(move || {
            log(&dir, 10 << 20, 3).follow(reader);
        });
        let mut children = Vec::new();
        for id in 0..4 {
            let mut cmd = Command::new("/bin/sh");
            cmd.args([
                "-c",
                &format!(
                    "i=0; while [ $i -lt 200 ]; do printf 'W{id}:%04d:aaaaaaaaaaaaaaaaaaaa\\n' \"$i\" >&2; i=$((i+1)); done"
                ),
            ]);
            unsafe {
                cmd.pre_exec(move || {
                    if libc::dup2(writer_fd, libc::STDERR_FILENO) < 0 {
                        return Err(io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
            children.push(cmd.spawn().unwrap());
        }
        unsafe { libc::close(writer_fd) };
        for mut c in children {
            assert!(c.wait().unwrap().success());
        }
        logger.join().unwrap();
        let content = fs::read_to_string(temp.path().join("server.log")).unwrap();
        let lines: Vec<_> = content.lines().collect();
        // Fast bursts may drop excess lines past WAITING, but every written line stays intact.
        assert!(lines.len() >= WAITING, "got only {} lines", lines.len());
        for line in lines {
            assert_eq!(line.len(), 28, "interleaved line: {line:?}");
            assert!(line.starts_with('W') && line.ends_with("aaaaaaaaaaaaaaaaaaaa"));
        }
    }
}
