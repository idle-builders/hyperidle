//! Git as a child process: a time limit, no prompts and none of the runner's environment.
use std::{
    ffi::OsStr,
    io::{self, Read},
    os::unix::process::CommandExt,
    path::Path,
    process::{Command, Output, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

const KEPT: [&str; 11] = [
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "TZ",
    "TMPDIR",
    "SSH_AUTH_SOCK",
    "SSH_AGENT_PID",
];

const DRAIN_AFTER_EXIT: Duration = Duration::from_millis(500);
const REAP_AFTER_KILL: Duration = Duration::from_secs(1);

fn command(cwd: &Path, kept: &[&str]) -> Command {
    let mut command = Command::new("git");
    command.current_dir(cwd).env_clear().envs(
        kept.iter()
            .filter_map(|name| Some((name, std::env::var_os(name).filter(|v| !v.is_empty())?))),
    );
    command
}

fn read(mut pipe: impl Read + Send + 'static) -> mpsc::Receiver<Vec<u8>> {
    let (send, chunks) = mpsc::channel();
    std::thread::spawn(move || {
        let mut chunk = [0; 4096];
        while let Ok(n @ 1..) = pipe.read(&mut chunk) {
            if send.send(chunk[..n].to_vec()).is_err() {
                break;
            }
        }
    });
    chunks
}

fn finish(mut command: Command, limit: Duration) -> io::Result<Output> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn()?;
    let group = child.id() as i32;
    let stdout = child.stdout.take().map(read);
    let stderr = child.stderr.take().map(read);
    let (exited, status) = mpsc::channel();
    std::thread::spawn(move || exited.send(child.wait()));
    let Ok(status) = status.recv_timeout(limit) else {
        unsafe { libc::kill(-group, libc::SIGKILL) };
        let _ = status.recv_timeout(REAP_AFTER_KILL);
        return Err(io::ErrorKind::TimedOut.into());
    };
    // A helper that left the process group can hold the pipes open after git exits.
    let until = Instant::now() + DRAIN_AFTER_EXIT;
    let collect = |chunks: Option<mpsc::Receiver<Vec<u8>>>| {
        let next = || {
            let left = until.saturating_duration_since(Instant::now());
            chunks.as_ref()?.recv_timeout(left).ok()
        };
        std::iter::from_fn(next).flatten().collect()
    };
    Ok(Output {
        status: status?,
        stdout: collect(stdout),
        stderr: collect(stderr),
    })
}

/// Git on a linked repository. Only the repository's own configuration is read.
pub(crate) fn run<S: AsRef<OsStr>>(cwd: &Path, args: &[S], limit: Duration) -> io::Result<Output> {
    let mut command = command(cwd, &KEPT);
    command
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ASKPASS", "/bin/false")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null");
    finish(command, limit)
}

/// `git init` of a working folder, with the person's own defaults.
pub(crate) fn init(cwd: &Path) -> io::Result<()> {
    let mut kept = KEPT.to_vec();
    kept.extend([
        "XDG_CONFIG_HOME",
        "GIT_CONFIG_GLOBAL",
        "GIT_CONFIG_NOSYSTEM",
    ]);
    let mut command = command(cwd, &kept);
    command.args(["init", "--quiet"]);
    let output = finish(command, Duration::from_secs(30))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "git init failed: {}",
            said(&output)
        )))
    }
}

/// What git had to say, without any GitHub token or URL credentials in it.
pub(crate) fn said(output: &Output) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let text = match stderr.trim() {
        "" => String::from_utf8_lossy(&output.stdout).trim().to_owned(),
        text => text.to_owned(),
    };
    redact(text)
}

fn redact(mut text: String) -> String {
    text = redact_url_credentials(text);
    for prefix in ["ghp_", "gho_", "ghu_", "ghs_", "ghr_"] {
        let mut from = 0;
        while let Some(start) = text[from..].find(prefix).map(|at| at + from) {
            let body = start + prefix.len();
            let length = text[body..]
                .find(|c: char| !c.is_ascii_alphanumeric())
                .unwrap_or(text.len() - body);
            if length >= 20 {
                text.replace_range(start..body + length, "[REDACTED]");
            }
            from = start + 1;
        }
    }
    text
}

/// Takes `user:password@` out of every `scheme://user:password@host`.
fn redact_url_credentials(mut text: String) -> String {
    let mut from = 0;
    while let Some(at) = text[from..].find("://") {
        from += at + 3;
        let end = text[from..]
            .find(|c: char| c.is_whitespace() || matches!(c, '/' | '?' | '#' | '\'' | '"' | ')'))
            .map_or(text.len(), |i| from + i);
        if let Some(at) = text[from..end].rfind('@') {
            text.replace_range(from..=from + at, "");
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_github_tokens_and_url_credentials() {
        let gh = "fatal: failed with ghp_1234567890abcdefghij123456 in output";
        assert_eq!(redact(gh.into()), "fatal: failed with [REDACTED] in output");
        let url = "fatal: unable to access 'https://user:s3cr3t-pass@example.invalid/org/repo.git/': failed";
        assert_eq!(
            redact(url.into()),
            "fatal: unable to access 'https://example.invalid/org/repo.git/': failed"
        );
        let at_in_user = "error: HTTP://a@b:p@ss@host.example/repo";
        assert_eq!(redact(at_in_user.into()), "error: HTTP://host.example/repo");
        let clean = "https://example.invalid/org/repo.git";
        assert_eq!(redact(clean.into()), clean);
    }
}
