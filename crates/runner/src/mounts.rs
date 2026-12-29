//! The folders linked to an agent, inside the folder a run works in.
#[cfg(test)]
pub(crate) mod tests;
use crate::{folders::is_reserved, git};
use std::{
    collections::BTreeMap,
    ffi::OsStr,
    fs, io,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

const WORKTREE: Duration = Duration::from_secs(120);
const LOOKUP: Duration = Duration::from_secs(30);
const LOCAL: Duration = Duration::from_secs(5);
const EXCLUDE_MARKER: &str = "# HyperIdle scaffolding exclusion";
pub(crate) const SCAFFOLDING: [&str; 10] = [
    ".fabric",
    "context",
    "knowledge",
    "work",
    "AGENTS.md",
    "CLAUDE.md",
    ".mcp.json",
    ".claude",
    ".agents",
    ".codex",
];

struct Folder {
    name: String,
    /// What the entry points at, or the entry itself when it is a real folder.
    path: PathBuf,
    git: bool,
    missing: bool,
}

/// Links and real folders in the agent's space, by name.
fn linked(space: &Path) -> io::Result<Vec<Folder>> {
    let entries = match fs::read_dir(space) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(e),
    };
    let mut folders = vec![];
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let kind = entry.file_type()?;
        if is_reserved(&name) || !(kind.is_symlink() || kind.is_dir() && !name.starts_with('.')) {
            continue;
        }
        let (path, missing) = match kind.is_symlink() {
            false => (entry.path(), false),
            true => match fs::canonicalize(entry.path()) {
                Ok(target) => (target, false),
                Err(_) => (fs::read_link(entry.path())?, true),
            },
        };
        folders.push(Folder {
            git: !missing && path.join(".git").exists(),
            name,
            path,
            missing,
        });
    }
    folders.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(folders)
}

/// The branch a working folder's worktrees are on: `agent/<space>/<working folder>`.
pub(crate) fn work_branch(space: &Path, folder: &Path) -> String {
    let name = format!(
        "agent/{}/{}",
        space.file_name().unwrap_or_default().to_string_lossy(),
        folder.strip_prefix(space).unwrap_or(folder).display()
    );
    name.chars()
        .flat_map(|c| {
            let kept = c.is_ascii_alphanumeric() || "/_.-".contains(c);
            std::iter::repeat_n(
                if kept { c } else { '-' },
                if kept { 1 } else { c.len_utf16() },
            )
        })
        .collect()
}

/// Repositories that could not be attached. The run does not start without them.
#[derive(Debug)]
pub(crate) struct NotAttached(pub(crate) Vec<(String, String)>);
impl std::error::Error for NotAttached {}
impl std::fmt::Display for NotAttached {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let each: Vec<_> = self
            .0
            .iter()
            .map(|(name, error)| {
                format!(
                    "Could not attach repo '{name}' to this run. {}",
                    reason(error)
                )
            })
            .collect();
        f.write_str(&each.join(" "))
    }
}

/// The word between `'` marks right before one of `after`.
fn quoted<'a>(line: &'a str, after: &str) -> Option<&'a str> {
    let at = line.to_ascii_lowercase().find(after)?;
    let before = line[..at].strip_suffix('\'')?;
    Some(&before[before.rfind('\'')? + 1..]).filter(|word| !word.is_empty())
}

fn reason(error: &str) -> String {
    let lower = error.to_lowercase();
    if let Some(branch) = error.lines().find_map(|line| {
        quoted(line, " is already checked out")
            .or_else(|| quoted(line, " is already used by worktree"))
    }) {
        return format!("The branch '{branch}' is already checked out elsewhere.");
    }
    if lower.contains("no space left on device") || lower.contains("enospc") {
        return "The disk is full.".into();
    }
    if lower.contains("could not lock config file")
        || [
            ".lock: file exists",
            ".lock': file exists",
            ".lock\": file exists",
        ]
        .iter()
        .any(|held| lower.contains(held))
    {
        return "Git could not lock the repo. Another Git operation may be in progress.".into();
    }
    if lower.contains("already exists and is not an empty directory")
        || lower.lines().any(|l| {
            l.strip_suffix("' already exists")
                .and_then(|s| s.rsplit_once("fatal: '"))
                .is_some_and(|(_, path)| !path.is_empty() && !path.contains('\''))
        })
    {
        return "A folder or file already occupies the repo's destination.".into();
    }
    let last = error.trim().lines().last().unwrap_or_default();
    let detail = ["error:", "fatal:"]
        .iter()
        .find(|p| last.to_ascii_lowercase().starts_with(*p))
        .map_or(last, |p| last[p.len()..].trim_start());
    if detail.is_empty() {
        "Git did not give a reason.".into()
    } else {
        format!("Git reported: {detail}")
    }
}

fn link_at(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_symlink())
}

/// Where a worktree's `.git` file points.
fn git_dir(checkout: &Path) -> Option<PathBuf> {
    let pointer = checkout.join(".git");
    if !pointer.is_file() {
        return None;
    }
    let text = fs::read_to_string(pointer).ok()?;
    let target = text.trim().strip_prefix("gitdir:")?.trim_start();
    (!target.is_empty() && !target.contains('\n')).then(|| checkout.join(target))
}

/// The git directory a repository and all its worktrees share.
fn common_dir(repo: &Path) -> Result<PathBuf, String> {
    let output =
        git::run(repo, &["rev-parse", "--git-common-dir"], LOOKUP).map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(git::said(&output));
    }
    let dir = String::from_utf8_lossy(&output.stdout);
    fs::canonicalize(repo.join(dir.trim())).map_err(|e| e.to_string())
}

fn own_git_dir(checkout: &Path, common: &Path) -> Option<PathBuf> {
    fs::canonicalize(git_dir(checkout)?)
        .ok()
        .filter(|dir| dir.starts_with(common.join("worktrees")) && *dir != common.join("worktrees"))
}

fn canonical(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_owned())
}

/// One queue per place on disk. For a repository: runs at once would meet on git's own locks.
/// For a working folder: cleanup and a starting run keep out of each other's way.
/// Working folders come before repositories, and several of them in order of path.
pub(crate) fn queue(path: &Path) -> Arc<Mutex<()>> {
    static QUEUES: Mutex<BTreeMap<PathBuf, Arc<Mutex<()>>>> = Mutex::new(BTreeMap::new());
    let path = canonical(path);
    let mut queues = QUEUES.lock().unwrap_or_else(PoisonError::into_inner);
    queues.retain(|_, queue| Arc::strong_count(queue) > 1);
    queues.entry(path).or_default().clone()
}

fn write_exclude(git_dir: &Path) -> io::Result<()> {
    let file = git_dir.join("info/exclude");
    fs::create_dir_all(git_dir.join("info"))?;
    let existing = match fs::read_to_string(&file) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e),
    };
    if existing.contains(EXCLUDE_MARKER) {
        return Ok(());
    }
    let paths = SCAFFOLDING.map(|p| format!("/{p}")).join("\n");
    fs::write(file, format!("{existing}\n{EXCLUDE_MARKER}\n{paths}\n"))
}

/// The worktree that is there, else the branch that is there, else a new branch from `HEAD`.
fn add_worktree(repo: &Path, at: &Path, branch: &str) -> Result<(), String> {
    let repo = canonical(repo);
    let common = common_dir(&repo)?;
    let lock = queue(&common);
    let _held = lock.lock().unwrap_or_else(PoisonError::into_inner);
    if own_git_dir(at, &common).is_some() {
        return Ok(());
    }
    let reference = format!("refs/heads/{branch}");
    let exists = git::run(&repo, &["show-ref", "--verify", &reference], LOOKUP)
        .is_ok_and(|o| o.status.success());
    let mut args: Vec<&OsStr> = vec!["worktree".as_ref(), "add".as_ref()];
    if !exists {
        args.extend([OsStr::new("-b"), branch.as_ref()]);
    }
    args.extend([OsStr::new("--"), at.as_os_str()]);
    if exists {
        args.push(branch.as_ref());
    }
    let output = git::run(&repo, &args, WORKTREE).map_err(|e| format!("git worktree add: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "git {} failed ({}): {}",
            args.join(OsStr::new(" ")).to_string_lossy(),
            output.status.code().unwrap_or(-1),
            git::said(&output)
        ));
    }
    if let Some(dir) = own_git_dir(at, &common) {
        write_exclude(&dir).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Attaches one repository. A helper takes the task owner's copy when the owner holds one.
fn attach(folder: &Folder, at: &Path, owner: Option<&Path>, branch: &str) -> Result<(), String> {
    let said = |e: io::Error| e.to_string();
    if let Some(owner) = owner.map(|o| o.join(&folder.name)) {
        let is_link = link_at(at);
        if (is_link || !at.exists()) && own_git_dir(&owner, &common_dir(&folder.path)?).is_some() {
            if is_link && fs::read_link(at).map_err(said)? != owner {
                fs::remove_file(at).map_err(said)?;
            }
            if !link_at(at) {
                symlink(&owner, at).map_err(said)?;
            }
            return Ok(());
        }
        if is_link {
            fs::remove_file(at).map_err(said)?;
        }
    }
    add_worktree(&folder.path, at, branch)
}

/// A plain folder is a link. A real folder or file already there is left alone.
fn link(target: &Path, at: &Path) -> io::Result<()> {
    match fs::symlink_metadata(at) {
        Ok(m) if m.is_symlink() => fs::remove_file(at)?,
        Ok(_) => return Ok(()),
        Err(_) => {}
    }
    symlink(target, at)
}

/// Puts the agent's linked folders into the working folder, which already exists.
pub(crate) fn mount(space: &Path, folder: &Path, owner: Option<&Path>) -> io::Result<()> {
    let mut places: Vec<_> = [Some(folder), owner]
        .into_iter()
        .flatten()
        .map(canonical)
        .collect();
    places.sort();
    places.dedup();
    let queues: Vec<_> = places.iter().map(|place| queue(place)).collect();
    let _held: Vec<_> = queues
        .iter()
        .map(|queue| queue.lock().unwrap_or_else(PoisonError::into_inner))
        .collect();
    let branch = work_branch(space, folder);
    let mut failed = vec![];
    for linked in linked(space)? {
        if linked.missing {
            hyperidle_domain::log::write(format!(
                "Skipping dangling link '{}' (target missing: {})",
                linked.name,
                linked.path.display()
            ));
            continue;
        }
        let at = folder.join(&linked.name);
        if linked.git {
            if let Err(error) = attach(&linked, &at, owner, &branch) {
                hyperidle_domain::log::write(format!(
                    "[space-folders] git worktree mount failed for '{}': {error}",
                    linked.name
                ));
                failed.push((linked.name, error));
            }
        } else if let Err(error) = link(&linked.path, &at) {
            hyperidle_domain::log::write(format!("Link failed for '{}': {error}", linked.name));
        }
    }
    if failed.is_empty() {
        Ok(())
    } else {
        Err(io::Error::other(NotAttached(failed)))
    }
}

/// Every working folder is a git repository: Codex refuses to work outside one.
pub(crate) fn init_repository(folder: &Path) -> io::Result<()> {
    if folder.join(".git").exists() {
        return Ok(());
    }
    git::init(folder)
}

/// A worktree directly inside a working folder. Links, and so shared copies, are not listed.
pub(crate) struct Worktree {
    checkout: PathBuf,
    git_dir: PathBuf,
}

pub(crate) fn worktrees(folder: &Path) -> Vec<Worktree> {
    fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|entry| {
            let checkout = entry.path();
            let git_dir = git_dir(&checkout)?;
            git_dir
                .to_string_lossy()
                .contains("/worktrees/")
                .then_some(Worktree { checkout, git_dir })
        })
        .collect()
}

/// Removes a clean worktree, then its branch if `own` made it and nothing is only there.
/// Git keeps a worktree with work in it, and the run's branch with commits.
pub(crate) fn remove_worktree(worktree: &Worktree, own: &str) -> Result<(), String> {
    let git_dir = canonical(&worktree.git_dir);
    let (Some(common), Some(repo)) = (git_dir.ancestors().nth(2), git_dir.ancestors().nth(3))
    else {
        return Ok(());
    };
    let lock = queue(common);
    let _held = lock.lock().unwrap_or_else(PoisonError::into_inner);
    let branch = fs::read_to_string(git_dir.join("HEAD"))
        .ok()
        .and_then(|head| Some(head.trim().strip_prefix("ref: refs/heads/")?.to_owned()));
    let args: [&OsStr; 6] = [
        "-c".as_ref(),
        // A repository set to hide new files would have them removed with the worktree.
        "status.showUntrackedFiles=normal".as_ref(),
        "worktree".as_ref(),
        "remove".as_ref(),
        "--".as_ref(),
        worktree.checkout.as_os_str(),
    ];
    let output = git::run(repo, &args, WORKTREE).map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(git::said(&output));
    }
    // The agent may have switched to one of the person's branches. Only the run's own goes.
    let Some(branch) = branch.filter(|b| b == own) else {
        return Ok(());
    };
    let reference = format!("refs/heads/{branch}");
    let exclude = format!("--exclude={reference}");
    let count = git::run(
        repo,
        &[
            "rev-list", "--count", &reference, "--not", &exclude, "--all",
        ],
        LOCAL,
    )
    .map_err(|e| e.to_string())?;
    if !count.status.success() || String::from_utf8_lossy(&count.stdout).trim() != "0" {
        return Ok(());
    }
    let output = git::run(repo, &["branch", "-D", &branch], LOCAL).map_err(|e| e.to_string())?;
    let said = git::said(&output);
    if output.status.success() || said.contains("not found") {
        Ok(())
    } else {
        Err(said)
    }
}
