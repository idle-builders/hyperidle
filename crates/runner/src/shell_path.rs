//! Where to look for programs. An app opened from Finder gets only the system folders, so the
//! person's login shell is asked once, when the runner starts.
use std::{
    io::Read,
    os::unix::process::CommandExt,
    path::PathBuf,
    process::{Command, Stdio},
    sync::{OnceLock, mpsc},
    time::Duration,
};

static SEARCH_PATH: OnceLock<String> = OnceLock::new();

// The marks keep what the shell prints on the way in and out from replacing the PATH.
const READ: &str = "/usr/bin/printf '\\036'; /usr/bin/printenv PATH && /usr/bin/printf '\\037'";

/// The PATH every program gets, once `enrich` has found one.
pub(crate) fn search_path() -> Option<&'static str> {
    SEARCH_PATH.get().map(String::as_str)
}

pub fn enrich() {
    if !cfg!(target_os = "macos") {
        return;
    }
    let shell = std::env::var_os("SHELL")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "/bin/zsh".into());
    let home = std::env::home_dir().unwrap_or_default();
    let fallbacks = [
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
        home.join(".local/bin"),
        home.join(".bun/bin"),
        home.join(".npm-global/bin"),
    ];
    let inherited = std::env::var("PATH").unwrap_or_default();
    if let Some(path) = resolve(
        Command::new(shell),
        Duration::from_secs(3),
        &fallbacks,
        &inherited,
    ) {
        let _ = SEARCH_PATH.set(path);
    }
}

fn resolve(
    shell: Command,
    limit: Duration,
    fallbacks: &[PathBuf],
    inherited: &str,
) -> Option<String> {
    let found = ask(shell, limit);
    let base = found.as_deref().unwrap_or(inherited);
    let added: Vec<&str> = fallbacks
        .iter()
        .filter(|dir| dir.is_dir())
        .filter_map(|dir| dir.to_str())
        .filter(|dir| !base.split(':').any(|known| known == *dir))
        .collect();
    if added.is_empty() {
        return found;
    }
    let parts: Vec<&str> = std::iter::once(base)
        .chain(added)
        .filter(|part| !part.is_empty())
        .collect();
    Some(parts.join(":"))
}

/// `-ilc` reads both the login and the interactive startup files.
fn ask(mut shell: Command, limit: Duration) -> Option<String> {
    // The person's startup files have no business with the runner's keys and databases.
    for (name, _) in std::env::vars_os() {
        if name == "DATABASE_URL" || name.as_encoded_bytes().starts_with(b"HYPERIDLE_") {
            shell.env_remove(name);
        }
    }
    let mut child = shell
        .args(["-ilc", READ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .ok()?;
    let group = i32::try_from(child.id()).ok()?;
    let pipe = child.stdout.take()?;
    let (done, answer) = mpsc::channel();
    std::thread::spawn(move || {
        let mut out = Vec::new();
        let read = pipe.take(1024 * 1024).read_to_end(&mut out);
        let status = child.wait();
        let ok = read.is_ok() && status.is_ok_and(|s| s.success());
        let _ = done.send(ok.then(|| String::from_utf8_lossy(&out).into_owned()));
    });
    let out = match answer.recv_timeout(limit) {
        Ok(out) => out?,
        Err(_) => {
            unsafe { libc::kill(-group, libc::SIGKILL) };
            return None;
        }
    };
    let start = out.find('\u{1e}')? + 1;
    let end = start + out[start..].find("\n\u{1f}")?;
    Some(out[start..end].to_owned()).filter(|path| !path.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{os::unix::fs::PermissionsExt, path::Path};

    const FINDER: &str = "/usr/bin:/bin:/usr/sbin:/sbin";
    const LOGIN: &str = "/opt/homebrew/bin:/Users/test/.local/bin:/Users/test/My Tools/bin";

    fn shell(dir: &Path, script: &str) -> Command {
        let path = dir.join("login-shell");
        std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut command = Command::new(path);
        command.env("PATH", FINDER);
        command
    }

    fn run(script: &str, fallbacks: &[PathBuf]) -> Option<String> {
        let dir = hyperidle_domain::temp::TempDir::new().unwrap();
        resolve(
            shell(dir.path(), script),
            Duration::from_secs(5),
            fallbacks,
            FINDER,
        )
    }

    #[test]
    fn asks_an_interactive_login_shell_and_ignores_its_chatter() {
        let script = format!(
            r#"[ "$1" = "-ilc" ] || exit 1
export PATH="{LOGIN}:$PATH"
echo "Starting shell"
/bin/sh -c "$2"
echo "Leaving shell""#
        );
        assert_eq!(run(&script, &[]).unwrap(), format!("{LOGIN}:{FINDER}"));
    }

    #[test]
    fn gives_nothing_when_the_shell_gives_nothing() {
        for script in [
            "exit 1",
            "echo 'Starting shell'; exit 0",
            r#"export PATH=""; /bin/sh -c "$2""#,
            r#"/bin/sh -c "$2"; exit 1"#,
        ] {
            assert_eq!(run(script, &[]), None, "{script}");
        }
        assert_eq!(
            resolve(
                Command::new("/nonexistent/shell"),
                Duration::from_secs(5),
                &[],
                FINDER
            ),
            None
        );
    }

    #[test]
    fn gives_up_on_a_shell_that_hangs_and_ignores_sigterm() {
        let dir = hyperidle_domain::temp::TempDir::new().unwrap();
        let started = std::time::Instant::now();
        let found = resolve(
            shell(dir.path(), "trap '' TERM; exec /bin/sleep 30"),
            Duration::from_millis(200),
            &[],
            FINDER,
        );
        assert_eq!(found, None);
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn appends_the_existing_fallback_folders_it_does_not_have() {
        let dir = hyperidle_domain::temp::TempDir::new().unwrap();
        let [a, b, missing, file] = ["a tools", "b", "missing", "file"].map(|n| dir.path().join(n));
        std::fs::create_dir(&a).unwrap();
        std::fs::create_dir(&b).unwrap();
        std::fs::write(&file, "").unwrap();
        let all = [a.clone(), missing, file, b.clone()];
        assert_eq!(
            run("exit 1", &all).unwrap(),
            format!("{FINDER}:{}:{}", a.display(), b.display())
        );
        let has_a = format!(r#"export PATH="{}:$PATH"; /bin/sh -c "$2""#, a.display());
        assert_eq!(
            run(&has_a, std::slice::from_ref(&a)).unwrap(),
            format!("{}:{FINDER}", a.display())
        );
        assert_eq!(
            run(&has_a, &[a.clone(), b.clone()]).unwrap(),
            format!("{}:{FINDER}:{}", a.display(), b.display())
        );
    }
}
