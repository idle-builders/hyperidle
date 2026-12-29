//! Real repositories, made here. The person's own git configuration is neither read nor changed.
use super::*;
use hyperidle_domain::temp::TempDir;
use std::{collections::BTreeSet, process::Command, sync::Once, time::Instant};

pub(crate) fn isolate() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| unsafe {
        std::env::set_var("GIT_CONFIG_GLOBAL", "/dev/null");
        std::env::set_var("GIT_CONFIG_NOSYSTEM", "1");
    });
}

pub(crate) fn sh(cwd: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(cwd)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@test.invalid")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@test.invalid")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

pub(crate) fn repo(at: &Path) -> PathBuf {
    fs::create_dir_all(at).unwrap();
    sh(at, &["init", "--quiet", "-b", "main"]);
    fs::write(at.join("README.md"), "init\n").unwrap();
    sh(at, &["add", "README.md"]);
    sh(at, &["commit", "--quiet", "-m", "init"]);
    fs::canonicalize(at).unwrap()
}

/// A temporary folder holding an agent's space and one task's working folder.
struct Fixture {
    _dir: TempDir,
    root: PathBuf,
    space: PathBuf,
    work: PathBuf,
}

fn fixture() -> Fixture {
    isolate();
    let dir = hyperidle_domain::temp::TempDir::new().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    let space = root.join("Bot");
    let work = space.join("tasks/t1");
    fs::create_dir_all(&work).unwrap();
    Fixture {
        _dir: dir,
        root,
        space,
        work,
    }
}

impl Fixture {
    fn add(&self, target: &Path) {
        symlink(target, self.space.join(target.file_name().unwrap())).unwrap();
    }
    fn repo(&self, name: &str) -> PathBuf {
        let repo = repo(&self.root.join(name));
        self.add(&repo);
        repo
    }
    fn mount(&self) -> io::Result<()> {
        mount(&self.space, &self.work, None)
    }
    fn tidy(&self) {
        let own = work_branch(&self.space, &self.work);
        for worktree in worktrees(&self.work) {
            let _ = remove_worktree(&worktree, &own);
        }
    }
}

fn branches(repo: &Path) -> BTreeSet<String> {
    sh(repo, &["branch", "--format=%(refname:short)"])
        .lines()
        .map(str::to_owned)
        .collect()
}

fn failures(result: io::Result<()>) -> Vec<(String, String)> {
    let error = result.unwrap_err();
    error
        .get_ref()
        .unwrap()
        .downcast_ref::<NotAttached>()
        .unwrap()
        .0
        .clone()
}

/// Everything of the person's repository that a run must leave as it was.
fn state(repo: &Path, branches: &[&str]) -> Vec<String> {
    let mut state = vec![
        sh(repo, &["symbolic-ref", "HEAD"]),
        sh(repo, &["rev-parse", "HEAD"]),
        sh(repo, &["status", "--porcelain", "--untracked-files=all"]),
        sh(repo, &["diff"]),
        sh(repo, &["diff", "--cached"]),
        sh(repo, &["stash", "list"]),
        sh(repo, &["config", "--list", "--local"]),
        fs::read_to_string(repo.join("README.md")).unwrap(),
        fs::read_to_string(repo.join("new.txt")).unwrap(),
    ];
    for branch in branches {
        state.push(sh(repo, &["rev-parse", branch]));
    }
    state
}

/// Uncommitted, staged, untracked and stashed work, and a second branch.
fn busy_repo(f: &Fixture) -> PathBuf {
    let repo = f.repo("mine");
    sh(&repo, &["branch", "feature"]);
    fs::write(repo.join("README.md"), "stashed\n").unwrap();
    sh(&repo, &["stash", "--quiet"]);
    fs::write(repo.join("staged.txt"), "staged\n").unwrap();
    sh(&repo, &["add", "staged.txt"]);
    fs::write(repo.join("README.md"), "half done\n").unwrap();
    fs::write(repo.join("new.txt"), "untracked\n").unwrap();
    repo
}

#[test]
fn the_persons_repository_is_left_alone_by_a_whole_run() {
    let f = fixture();
    let repo = busy_repo(&f);
    let before = state(&repo, &["main", "feature"]);

    f.mount().unwrap();
    let copy = f.work.join("mine");
    assert_eq!(state(&repo, &["main", "feature"]), before);
    // From the commit at HEAD, without anything uncommitted.
    assert_eq!(
        fs::read_to_string(copy.join("README.md")).unwrap(),
        "init\n"
    );
    assert!(!copy.join("new.txt").exists());
    assert_eq!(
        sh(&copy, &["symbolic-ref", "--short", "HEAD"]).trim(),
        "agent/Bot/tasks/t1"
    );

    f.tidy();
    assert!(!copy.exists());
    assert_eq!(state(&repo, &["main", "feature"]), before);
    assert_eq!(
        branches(&repo),
        ["feature", "main"].map(String::from).into()
    );
}

#[test]
fn a_worktree_with_any_work_in_it_stays_with_its_branch() {
    for kind in ["changed", "staged", "untracked", "hidden", "locked"] {
        let f = fixture();
        let repo = f.repo("mine");
        f.mount().unwrap();
        let copy = f.work.join("mine");
        match kind {
            "changed" => fs::write(copy.join("README.md"), "more\n").unwrap(),
            "staged" => {
                fs::write(copy.join("a"), "a").unwrap();
                sh(&copy, &["add", "a"]);
            }
            "untracked" => fs::write(copy.join("a"), "a").unwrap(),
            "hidden" => {
                sh(&repo, &["config", "status.showUntrackedFiles", "no"]);
                fs::write(copy.join("a"), "a").unwrap();
            }
            _ => {
                sh(&repo, &["worktree", "lock", copy.to_str().unwrap()]);
            }
        }
        f.tidy();
        assert!(copy.join("README.md").is_file(), "{kind}");
        assert!(branches(&repo).contains("agent/Bot/tasks/t1"), "{kind}");
    }
}

#[test]
fn a_branch_with_commits_outlives_its_worktree_and_an_empty_one_goes() {
    let f = fixture();
    let worked = f.repo("worked");
    let idle = f.repo("idle");
    f.mount().unwrap();
    let copy = f.work.join("worked");
    fs::write(copy.join("work.txt"), "agent work\n").unwrap();
    sh(&copy, &["add", "-A"]);
    sh(&copy, &["commit", "--quiet", "-m", "add work"]);
    let head = sh(&copy, &["rev-parse", "HEAD"]);

    f.tidy();
    f.tidy();

    assert!(!copy.exists() && !f.work.join("idle").exists());
    assert_eq!(sh(&worked, &["rev-parse", "agent/Bot/tasks/t1"]), head);
    assert_eq!(branches(&idle), ["main".to_owned()].into());
    assert_eq!(sh(&idle, &["worktree", "list"]).lines().count(), 1);
}

#[test]
fn a_branch_the_agent_switched_to_is_never_deleted() {
    let f = fixture();
    let repo = f.repo("mine");
    sh(&repo, &["branch", "feature"]);
    f.mount().unwrap();
    let copy = f.work.join("mine");
    // No commits of its own: all of it is on main too.
    sh(&copy, &["checkout", "--quiet", "feature"]);
    f.tidy();
    assert!(!copy.exists());
    assert_eq!(
        branches(&repo),
        ["agent/Bot/tasks/t1", "feature", "main"]
            .map(String::from)
            .into()
    );
}

#[test]
fn cleanup_leaves_links_plain_folders_and_the_working_folder() {
    let f = fixture();
    let notes = f.root.join("notes");
    fs::create_dir(&notes).unwrap();
    fs::write(notes.join("n"), "n").unwrap();
    f.add(&notes);
    let shared = repo(&f.root.join("shared"));
    sh(
        &shared,
        &["worktree", "add", "-q", "-b", "other", "../other-copy"],
    );
    let other = f.root.join("other-copy");
    symlink(&other, f.work.join("shared")).unwrap();
    f.mount().unwrap();
    init_repository(&f.work).unwrap();
    fs::create_dir(f.work.join("own")).unwrap();
    repo(&f.work.join("own"));

    assert!(worktrees(&f.work).is_empty());
    f.tidy();
    assert!(other.join("README.md").is_file());
    assert_eq!(fs::read_to_string(f.work.join("notes/n")).unwrap(), "n");
}

#[test]
fn a_plain_folder_is_linked_and_a_dangling_one_skipped() {
    let f = fixture();
    let docs = f.root.join("docs");
    fs::create_dir(&docs).unwrap();
    f.add(&docs);
    f.add(&f.root.join("gone"));
    f.mount().unwrap();
    assert_eq!(fs::read_link(f.work.join("docs")).unwrap(), docs);
    assert!(fs::symlink_metadata(f.work.join("gone")).is_err());

    // A stale link in its place is replaced; a real folder is not.
    fs::remove_file(f.work.join("docs")).unwrap();
    symlink(f.root.join("stale"), f.work.join("docs")).unwrap();
    f.mount().unwrap();
    assert_eq!(fs::read_link(f.work.join("docs")).unwrap(), docs);
    fs::remove_file(f.work.join("docs")).unwrap();
    fs::create_dir(f.work.join("docs")).unwrap();
    fs::write(f.work.join("docs/draft"), "keep").unwrap();
    f.mount().unwrap();
    assert_eq!(
        fs::read_to_string(f.work.join("docs/draft")).unwrap(),
        "keep"
    );
}

#[test]
fn the_space_lists_links_and_real_folders() {
    let f = fixture();
    let target = f.root.join("real");
    fs::create_dir_all(target.join(".git")).unwrap();
    for name in ["Tasks", ".Codex", "Work", "context", "AGENTS.md", ".git"] {
        symlink(&target, f.space.join(name)).unwrap_or_default();
    }
    fs::create_dir(f.space.join(".hidden")).unwrap();
    fs::write(f.space.join("file"), "").unwrap();
    fs::create_dir(f.space.join("plain")).unwrap();
    symlink(&target, f.space.join(".linked")).unwrap();
    symlink(f.root.join("gone"), f.space.join("gone")).unwrap();
    symlink("../real", f.space.join("repo")).unwrap();
    let listed: Vec<_> = linked(&f.space)
        .unwrap()
        .into_iter()
        .map(|l| (l.name, l.path, l.git, l.missing))
        .collect();
    assert_eq!(
        listed,
        [
            (".linked".into(), target.clone(), true, false),
            ("gone".into(), f.root.join("gone"), false, true),
            ("plain".into(), f.space.join("plain"), false, false),
            ("repo".into(), target.clone(), true, false),
        ]
    );
    assert!(linked(&f.root.join("nowhere")).unwrap().is_empty());
}

#[test]
fn a_real_folder_repository_in_the_space_gets_a_worktree() {
    let f = fixture();
    repo(&f.space.join("inside"));
    f.mount().unwrap();
    assert!(f.work.join("inside/.git").is_file());
}

#[test]
fn a_folder_inside_a_larger_repository_is_only_linked() {
    let f = fixture();
    let outer = repo(&f.root.join("outer"));
    fs::create_dir(outer.join("part")).unwrap();
    f.add(&outer.join("part"));
    f.mount().unwrap();
    assert_eq!(
        fs::read_link(f.work.join("part")).unwrap(),
        outer.join("part")
    );
    assert_eq!(branches(&outer), ["main".to_owned()].into());
}

#[test]
fn a_detached_head_is_the_base_of_the_new_branch() {
    let f = fixture();
    let repo = f.repo("mine");
    sh(&repo, &["checkout", "--quiet", "--detach"]);
    sh(
        &repo,
        &["commit", "--quiet", "--allow-empty", "-m", "aside"],
    );
    let head = sh(&repo, &["rev-parse", "HEAD"]);
    f.mount().unwrap();
    assert_eq!(sh(&f.work.join("mine"), &["rev-parse", "HEAD"]), head);
}

#[test]
fn an_attached_worktree_is_reused_and_a_removed_one_comes_back() {
    let f = fixture();
    let repo = f.repo("mine");
    f.mount().unwrap();
    let copy = f.work.join("mine");
    fs::write(copy.join("draft"), "d").unwrap();
    f.mount().unwrap();
    assert!(copy.join("draft").is_file());
    sh(&copy, &["add", "draft"]);
    sh(&copy, &["commit", "--quiet", "-m", "draft"]);
    sh(&repo, &["worktree", "remove", copy.to_str().unwrap()]);
    f.mount().unwrap();
    assert!(copy.join("draft").is_file());
}

#[test]
fn a_worktree_gets_the_old_exclude_file() {
    let f = fixture();
    f.repo("mine");
    f.mount().unwrap();
    let exclude = git_dir(&f.work.join("mine")).unwrap().join("info/exclude");
    assert_eq!(
        fs::read_to_string(exclude).unwrap(),
        "\n# HyperIdle scaffolding exclusion\n/.fabric\n/context\n/knowledge\n/work\n/AGENTS.md\n\
         /CLAUDE.md\n/.mcp.json\n/.claude\n/.agents\n/.codex\n"
    );
}

#[test]
fn a_branch_in_use_elsewhere_fails_and_leaves_no_folder() {
    let f = fixture();
    let repo = f.repo("mine");
    sh(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "agent/Bot/tasks/t1",
            "../blocking",
        ],
    );
    let result = f.mount();
    let message = result.as_ref().unwrap_err().to_string();
    assert_eq!(
        message,
        "Could not attach repo 'mine' to this run. The branch 'agent/Bot/tasks/t1' is already checked out elsewhere."
    );
    assert_eq!(failures(result)[0].0, "mine");
    assert!(!f.work.join("mine").exists());
}

#[test]
fn files_already_in_the_destination_are_kept_and_other_folders_still_mount() {
    let f = fixture();
    f.repo("mine");
    f.repo("zed");
    fs::create_dir(f.work.join("mine")).unwrap();
    fs::write(f.work.join("mine/draft.txt"), "Saved work").unwrap();
    let message = f.mount().unwrap_err().to_string();
    assert_eq!(
        message,
        "Could not attach repo 'mine' to this run. A folder or file already occupies the repo's destination."
    );
    assert_eq!(
        fs::read_to_string(f.work.join("mine/draft.txt")).unwrap(),
        "Saved work"
    );
    assert!(f.work.join("zed/.git").is_file());
}

#[test]
fn reasons_read_as_they_did() {
    for (error, said) in [
        ("write: No space left on device", "The disk is full."),
        (
            "error: could not lock config file .git/config: File exists",
            "Git could not lock the repo. Another Git operation may be in progress.",
        ),
        (
            "Unable to create '/r/.git/index.lock': File exists.",
            "Git could not lock the repo. Another Git operation may be in progress.",
        ),
        (
            "fatal: '/w/mine' already exists",
            "A folder or file already occupies the repo's destination.",
        ),
        (
            "fatal: '' already exists",
            "Git reported: '' already exists",
        ),
        (
            "fatal: 'a' b 'c' already exists",
            "Git reported: 'a' b 'c' already exists",
        ),
        (
            "fatal: 'x' is already used by worktree at '/w'",
            "The branch 'x' is already checked out elsewhere.",
        ),
        (
            "Preparing worktree\nfatal: invalid reference: x",
            "Git reported: invalid reference: x",
        ),
        ("", "Git did not give a reason."),
    ] {
        assert_eq!(reason(error), said, "{error}");
    }
}

#[test]
fn branch_names_keep_only_what_git_takes() {
    for (space, work, expected) in [
        (
            "/s/Eve.é🚀~x",
            "/s/Eve.é🚀~x/conversations/th/bot_1",
            "agent/Eve.----x/conversations/th/bot_1",
        ),
        (
            "/s/Привет-мир-🚀",
            "/s/Привет-мир-🚀/tasks/t-1",
            "agent/-------------/tasks/t-1",
        ),
        (
            "/s/日本語-テスト",
            "/s/日本語-テスト/tasks/t_2",
            "agent/-------/tasks/t_2",
        ),
        (
            "/s/مرحبا-🌍",
            "/s/مرحبا-🌍/tasks/t3",
            "agent/--------/tasks/t3",
        ),
    ] {
        assert_eq!(
            work_branch(Path::new(space), Path::new(work)),
            expected,
            "{space}"
        );
    }
}

#[test]
fn a_helper_shares_the_owners_copy_of_the_same_repository_only() {
    for same in [true, false] {
        let f = fixture();
        let owned = f.repo("project");
        f.mount().unwrap();
        let helper = f.root.join("Helper");
        let folder = helper.join("tasks/t1");
        fs::create_dir_all(&folder).unwrap();
        let theirs = if same {
            owned.clone()
        } else {
            repo(&f.root.join("elsewhere"))
        };
        symlink(&theirs, helper.join("project")).unwrap();
        mount(&helper, &folder, Some(&f.work)).unwrap();
        mount(&helper, &folder, Some(&f.work)).unwrap();
        fs::write(folder.join("project/answer.txt"), "Helper's answer").unwrap();
        let status = sh(&f.work.join("project"), &["status", "--short"]);
        assert_eq!(status, if same { "?? answer.txt\n" } else { "" });
        assert_eq!(link_at(&folder.join("project")), same);
        // Without an owner any more the link to the shared copy is still a worktree of it.
        if same {
            mount(&helper, &folder, Some(&f.root.join("nobody"))).unwrap();
            assert!(folder.join("project/.git").is_file());
            assert!(!link_at(&folder.join("project")));
        }
    }
}

#[test]
fn two_agents_and_two_runs_at_once_do_not_collide() {
    let f = fixture();
    let repo = f.repo("mine");
    let other = f.root.join("Other");
    let folder = other.join("tasks/t1");
    fs::create_dir_all(&folder).unwrap();
    symlink(&repo, other.join("mine")).unwrap();
    std::thread::scope(|s| {
        for (space, work) in [(&f.space, &f.work), (&other, &folder), (&f.space, &f.work)] {
            s.spawn(move || mount(space, work, None).unwrap());
        }
    });
    assert!(f.work.join("mine/.git").is_file() && folder.join("mine/.git").is_file());
    assert_eq!(branches(&repo).len(), 3);
}

#[test]
fn a_working_folder_becomes_a_repository_once() {
    let f = fixture();
    init_repository(&f.work).unwrap();
    assert!(f.work.join(".git").is_dir());
    let config = f.work.join(".git/config");
    fs::write(&config, "[hyperidle]\n\tkept = true\n").unwrap();
    init_repository(&f.work).unwrap();
    assert!(fs::read_to_string(config).unwrap().contains("kept"));
}

#[test]
fn a_repository_hook_runs_without_the_runners_environment() {
    use std::os::unix::fs::PermissionsExt;
    let f = fixture();
    let repo = f.repo("mine");
    let hook = repo.join(".git/hooks/post-checkout");
    let seen = f.root.join("seen");
    fs::write(&hook, format!("#!/bin/sh\nenv > '{}'\n", seen.display())).unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    f.mount().unwrap();
    let env = fs::read_to_string(seen).unwrap();
    assert!(env.contains("GIT_TERMINAL_PROMPT=0"));
    assert!(env.contains("GIT_CONFIG_GLOBAL=/dev/null"));
    // cargo sets these for the test itself.
    assert!(!env.contains("CARGO_"));
}

#[test]
fn git_that_hangs_is_stopped_with_what_it_started() {
    let f = fixture();
    let start = Instant::now();
    let error = crate::git::run(
        &f.root,
        &["-c", "alias.wait=!sleep 30", "wait"],
        Duration::from_millis(300),
    )
    .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    assert!(start.elapsed() < Duration::from_secs(5));
}

#[test]
fn a_helper_that_leaves_the_process_group_and_holds_pipes_open_does_not_hang() {
    struct KillPid(PathBuf);
    impl Drop for KillPid {
        fn drop(&mut self) {
            if let Ok(pid) = fs::read_to_string(&self.0)
                && let Ok(pid) = pid.trim().parse::<i32>()
            {
                unsafe { libc::kill(pid, libc::SIGKILL) };
            }
        }
    }
    let f = fixture();
    for hanging in [false, true] {
        let pid_file = f.root.join(format!("escaped-{hanging}.pid"));
        let _kill = KillPid(pid_file.clone());
        let tail = if hanging { "sleep 30" } else { "echo done" };
        let alias = format!(
            "alias.esc=!perl -MPOSIX -e 'my $p = fork(); if ($p == 0) {{ POSIX::setsid(); open my $f, \">\", $ARGV[0]; print $f $$; close $f; sleep 30; exit 0; }}' '{}'; {tail}",
            pid_file.display()
        );
        let start = Instant::now();
        let limit = Duration::from_millis(if hanging { 300 } else { 10_000 });
        let result = crate::git::run(&f.root, &["-c", &alias, "esc"], limit);
        // The helper holds the pipes for 30 s.
        assert!(
            start.elapsed() < Duration::from_secs(15),
            "hanging={hanging} took {:?}",
            start.elapsed()
        );
        if hanging {
            assert_eq!(result.unwrap_err().kind(), io::ErrorKind::TimedOut);
        } else {
            let output = result.unwrap();
            assert!(output.status.success());
            assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "done");
        }
    }
}

#[test]
fn linked_variants_bare_worktree_unicode_file_in_way_and_checked_out_branch() {
    let f = fixture();

    // Bare repo has no .git inside, so it is linked like a plain folder.
    let bare = f.root.join("bare.git");
    fs::create_dir(&bare).unwrap();
    sh(&bare, &["init", "--quiet", "--bare"]);
    f.add(&bare);

    // Linked folder that is itself a worktree of a main repo.
    let main_repo = repo(&f.root.join("main-repo"));
    let user_wt = f.root.join("user-wt");
    sh(
        &main_repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "dev",
            user_wt.to_str().unwrap(),
        ],
    );
    fs::write(user_wt.join("dev.txt"), "dev\n").unwrap();
    sh(&user_wt, &["add", "dev.txt"]);
    sh(&user_wt, &["commit", "--quiet", "-m", "dev"]);
    f.add(&user_wt);

    // Folder name with spaces, Cyrillic, Japanese and emoji.
    let uni = repo(&f.root.join("My Проект 日本語 🚀"));
    f.add(&uni);

    f.mount().unwrap();
    assert_eq!(fs::read_link(f.work.join("bare.git")).unwrap(), bare);
    assert!(f.work.join("user-wt/dev.txt").is_file());
    assert!(f.work.join("My Проект 日本語 🚀/.git").is_file());

    f.tidy();
    assert!(!f.work.join("user-wt").exists());
    assert!(user_wt.join("dev.txt").is_file());
    assert_eq!(
        sh(&user_wt, &["symbolic-ref", "--short", "HEAD"]).trim(),
        "dev"
    );
    assert!(!f.work.join("My Проект 日本語 🚀").exists());

    // Regular file occupying a git repo destination is kept untouched.
    let blocked = fixture();
    blocked.repo("mine");
    fs::write(blocked.work.join("mine"), "keep me").unwrap();
    assert_eq!(
        blocked.mount().unwrap_err().to_string(),
        "Could not attach repo 'mine' to this run. A folder or file already occupies the repo's destination."
    );
    assert_eq!(
        fs::read_to_string(blocked.work.join("mine")).unwrap(),
        "keep me"
    );

    // Person's own checked-out branch with the run's branch name blocks attach cleanly.
    let same_branch = fixture();
    let r = same_branch.repo("mine");
    sh(&r, &["checkout", "--quiet", "-b", "agent/Bot/tasks/t1"]);
    assert_eq!(
        same_branch.mount().unwrap_err().to_string(),
        "Could not attach repo 'mine' to this run. The branch 'agent/Bot/tasks/t1' is already checked out elsewhere."
    );
    assert!(!same_branch.work.join("mine").exists());
}

#[test]
fn stash_survives_cleanup_submodule_keeps_worktree_and_signing_or_global_lfs_do_not_block() {
    let f = fixture();
    let r = f.repo("mine");
    sh(&r, &["config", "commit.gpgsign", "true"]);
    sh(&r, &["config", "gpg.program", "/bin/false"]);
    f.mount().unwrap();
    let copy = f.work.join("mine");
    fs::write(copy.join("README.md"), "stashed\n").unwrap();
    sh(&copy, &["stash", "push", "--quiet", "-m", "from-wt"]);
    f.tidy();
    assert!(!copy.exists());
    assert!(sh(&r, &["stash", "list"]).contains("from-wt"));

    // Initialized submodule prevents git worktree remove from deleting the worktree.
    let sub_f = fixture();
    let sub_src = repo(&sub_f.root.join("sub-src"));
    let r_sub = sub_f.repo("with-sub");
    sh(
        &r_sub,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "--quiet",
            "add",
            sub_src.to_str().unwrap(),
            "sub",
        ],
    );
    sh(&r_sub, &["commit", "--quiet", "-m", "add sub"]);
    sub_f.mount().unwrap();
    let sub_copy = sub_f.work.join("with-sub");
    sh(
        &sub_copy,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "--quiet",
            "update",
            "--init",
        ],
    );
    sub_f.tidy();
    assert!(sub_copy.join("sub/README.md").is_file());
}

#[test]
fn concurrent_mount_and_cleanup_on_same_repo_and_folder_do_not_collide() {
    let f = fixture();
    let r = f.repo("mine");
    let other_work = f.space.join("tasks/t2");
    fs::create_dir_all(&other_work).unwrap();
    mount(&f.space, &other_work, None).unwrap();
    let wts = worktrees(&other_work);
    let own2 = work_branch(&f.space, &other_work);
    std::thread::scope(|s| {
        s.spawn(|| mount(&f.space, &f.work, None).unwrap());
        s.spawn(|| {
            let lock = queue(&other_work);
            let _held = lock.lock().unwrap();
            for wt in &wts {
                remove_worktree(wt, &own2).unwrap();
            }
        });
    });
    assert!(f.work.join("mine/.git").is_file());
    assert!(!other_work.join("mine").exists());
    assert_eq!(
        branches(&r),
        ["agent/Bot/tasks/t1", "main"].map(String::from).into()
    );
}

#[test]
fn finished_working_folders_release_their_queues() {
    let root = TempDir::new().unwrap();
    let held = queue(root.path());
    let finished: Vec<_> = (0..100)
        .map(|i| Arc::downgrade(&queue(&root.path().join(i.to_string()))))
        .collect();
    assert!(Arc::ptr_eq(&held, &queue(root.path())));
    assert_eq!(finished.iter().filter(|q| q.upgrade().is_some()).count(), 0);
}
