//! What the old app said when it could not start or crashed, and what its buttons did. Also the
//! window's share of the workspace's log.
use hyperidle_domain::{log, startup::StartFailure};
use rune::{MessageButton, MessageDialog, MessageKind};
use std::{
    env,
    ffi::{OsStr, OsString},
    io::{Read, Write},
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

const CRASH: &str = "HyperIdle encountered an unexpected error";

/// The logs folder of the workspace this process is on.
static LOGS: Mutex<Option<PathBuf>> = Mutex::new(None);
/// One crash per process: a second panicking thread waits rather than opening a second box.
static CRASHING: AtomicBool = AtomicBool::new(false);

fn logs() -> Option<PathBuf> {
    LOGS.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

/// Electron 43.8.7 binds Return to `defaultId` and Escape to the other button (when 2 buttons and
/// neither is named Cancel/No).
fn button(label: &str, index: usize, default: usize) -> MessageButton {
    if index == default {
        MessageButton::default_action(label)
    } else {
        MessageButton::cancel(label)
    }
}

fn dialog(failure: &StartFailure) -> MessageDialog {
    let (first, default) = match failure {
        StartFailure::Locked => ("Retry", 0),
        StartFailure::Newer { .. } => ("Open Backups Folder", 1),
        _ => ("Open Logs", 1),
    };
    // Electron 43.8.7 maps both `warning` and `error` to `NSAlertStyleCritical` on macOS.
    MessageDialog::new(failure.message())
        .kind(MessageKind::Error)
        .title("HyperIdle")
        .detail(failure.detail())
        .button(button(first, 0, default))
        .button(button("Quit", 1, default))
}

fn crash_dialog(reason: &str, logs: &Path) -> MessageDialog {
    MessageDialog::error(CRASH)
        .detail(format!("{reason}\n\nCheck logs at {}", logs.display()))
        .button(MessageButton::default_action("OK"))
}

/// What to hand to `open`, and whether to start again.
fn answer(
    failure: &StartFailure,
    pressed: Option<usize>,
    profile: &Path,
) -> (Vec<Vec<OsString>>, bool) {
    if pressed != Some(0) {
        return (vec![], false);
    }
    let logs = vec![profile.join("logs").into_os_string()];
    let open = match failure {
        StartFailure::Locked => return (vec![], true),
        StartFailure::Newer { folder, .. } => vec![vec![folder.clone().into_os_string()]],
        StartFailure::Migration { data, .. } => {
            vec![logs, vec!["-R".into(), data.clone().into_os_string()]]
        }
        _ => vec![logs],
    };
    (open, false)
}

/// Only the bundled app shows a box, unless suppressed for tests or scripts.
fn may_show() -> bool {
    env::var_os("HYPERIDLE_NO_DIALOG").is_none()
        && env::current_exe().is_ok_and(|exe| {
            exe.parent().is_some_and(|dir| {
                dir.ends_with("Contents/MacOS")
                    && dir.parent().is_some_and(|c| c.join("Info.plist").is_file())
            })
        })
}

fn show(dialog: &MessageDialog) -> Option<usize> {
    if !may_show() {
        let _ = writeln!(std::io::stderr(), "{dialog:?}");
        return None;
    }
    hyperidle_menu::prepare_dialog();
    dialog.show()
}

fn sibling(name: &str) -> Option<PathBuf> {
    let path = env::current_exe().ok()?.with_file_name(name);
    path.is_file().then_some(path)
}

/// Starts or resumes a workspace. The reason, when the old app had a message for it.
pub fn start(profile: &Path, op: &str) -> Result<(), Option<StartFailure>> {
    let launcher = sibling("hyperidle").ok_or(None)?;
    let out = Command::new(launcher)
        .arg(op)
        .arg(profile)
        .output()
        .map_err(|_| None)?;
    if out.status.success() {
        return Ok(());
    }
    Err(StartFailure::find(&out.stderr))
}

/// A process of this program that only shows a box.
fn boxed() -> Option<Command> {
    let mut command = Command::new(env::current_exe().ok()?);
    command.stdin(Stdio::null()).process_group(0);
    Some(command)
}

/// Shows the message of a failed start. `then` is what Retry leads to: `open`, `login`, or the
/// support folder of the Workspaces screen that asked.
pub fn spawn_box(profile: &Path, failure: &StartFailure, then: &OsStr) -> Option<Child> {
    boxed()?
        .arg("--failed")
        .arg(profile)
        .arg(failure.line())
        .arg(then)
        .spawn()
        .ok()
}

/// `--failed`: the whole life of the process that shows a failed start.
pub fn failed(profile: &Path, mut failure: StartFailure, then: &OsStr) {
    let login = then == "login";
    loop {
        let pressed = show(&dialog(&failure));
        let (open, retry) = answer(&failure, pressed, profile);
        for args in open {
            let _ = Command::new("/usr/bin/open").args(args).status();
        }
        if !retry {
            return;
        }
        match start(profile, if login { "resume" } else { "start" }) {
            Ok(()) if login => return,
            Ok(()) => break,
            Err(Some(next)) => failure = next,
            Err(None) => return,
        }
    }
    if then != "open"
        && let Some(id) = crate::local::marker(profile)
    {
        let _ = crate::onboarding::save_last(Path::new(then), &id);
    }
    if let Some(launcher) = sibling("hyperidle") {
        let _ = Command::new(launcher).arg("open").arg(profile).exec();
    }
}

/// `--crashed`: the whole life of the process that shows a crash.
pub fn crashed(logs: &Path) {
    let mut bytes = Vec::new();
    let _ = std::io::stdin().read_to_end(&mut bytes);
    show(&crash_dialog(&in_box(&bytes), logs));
}

/// The process that writes `logs`, as the workspace's host has one.
fn writer(logs: &Path) -> Option<Command> {
    let mut command = Command::new(sibling("hyperidle-host")?);
    command.arg("--log").arg(logs);
    Some(command)
}

/// From here on this process's errors, and its crash, go to the log of the workspace in `folder`.
pub fn watch(folder: &Path) {
    let dir = folder.join("logs");
    *LOGS.lock().unwrap_or_else(PoisonError::into_inner) = Some(dir.clone());
    log::restore_stderr();
    // The Workspaces screen and the login start are on no workspace.
    if crate::local::marker(folder).is_some()
        && let Some(mut writer) = writer(&dir)
    {
        log::take_stderr(&mut writer);
    }
}

/// Written and flushed before this returns, whatever stderr is.
fn append(dir: &Path, line: &str) {
    let written = writer(dir).and_then(|mut writer| {
        let mut child = writer
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()
            .ok()?;
        child.stdin.take()?.write_all(line.as_bytes()).ok()?;
        child.wait().ok()
    });
    if written.is_none() {
        let _ = std::io::stderr().write_all(line.as_bytes());
    }
}

fn in_box(reason: &[u8]) -> String {
    String::from_utf8_lossy(reason).replace('\0', "")
}

/// A panic's words can quote what a person wrote, so the log leaves out sliced strings, extra
/// lines, quoted values and control characters.
fn private(reason: &str) -> String {
    let mut line = reason.lines().next().unwrap_or_default();
    for cut in ["; it is inside ", " of `", " when slicing `"] {
        if let Some((head, _)) = line.split_once(cut) {
            line = head;
        }
    }
    let mut kept: String = line.chars().filter(|c| !c.is_control()).take(300).collect();
    if let Some(at) = kept.find('"') {
        kept.truncate(at);
        kept.push('…');
    }
    kept
}

/// As the old app: any uncaught error, on any thread, is written down, shown and ends it.
pub fn catch_crashes() {
    std::panic::set_hook(Box::new(|panic| {
        // Only the first crashing thread says so; the others wait for it to end the process.
        if CRASHING.swap(true, Ordering::SeqCst) {
            std::thread::sleep(Duration::from_secs(5));
            std::process::exit(1);
        }
        let payload = panic.payload();
        let said = payload
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
            .unwrap_or("panic");
        let reason = private(said);
        let at = panic
            .location()
            .map(|at| format!(" at {}:{}", at.file(), at.line()))
            .unwrap_or_default();
        let entry = format!("FATAL (uncaught exception): {reason}{at}\n");
        if let Some(dir) = logs() {
            append(&dir, &entry);
            if may_show()
                && let Some(mut shown) = boxed()
            {
                // Do not keep the dead window's log pipe open while the crash box sits on screen.
                // A panic can exceed the Mac's argument limit. Keep its words off the command line.
                if let Ok(mut child) = shown
                    .stderr(Stdio::null())
                    .stdin(Stdio::piped())
                    .arg("--crashed")
                    .arg(&dir)
                    .spawn()
                    && let Some(mut pipe) = child.stdin.take()
                {
                    let _ = pipe.write_all(said.as_bytes());
                }
            }
        } else {
            let _ = std::io::stderr().write_all(entry.as_bytes());
        }
        std::process::exit(1);
    }));
}

/// The old window's console errors.
pub fn window_error(message: &str) {
    log::desktop(
        "renderer console",
        serde_json::json!({"level":"error","message":message}),
    );
}

#[cfg(test)]
#[path = "failure_tests.rs"]
mod tests;
