use super::*;
use hyperidle_domain::Lock;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize},
    mpsc,
};

const SOON: Duration = Duration::from_secs(20);

/// A workspace whose "host" holds its lock until the file returned is dropped.
fn host(root: &Path, name: &str) -> (PathBuf, Lock) {
    let profile = root.join(name);
    fs::create_dir_all(&profile).unwrap();
    let lock = File::create(profile.join("host.lock")).unwrap();
    lock.lock().unwrap();
    (profile, Lock(lock))
}

fn until(mut done: impl FnMut() -> bool) {
    let end = Instant::now() + SOON;
    while !done() {
        assert!(Instant::now() < end, "timed out");
        thread::sleep(Duration::from_millis(5));
    }
}

fn say(root: &Path, words: &str) -> String {
    let mut stream = UnixStream::connect(socket(root)).unwrap();
    stream.write_all(words.as_bytes()).unwrap();
    let _ = stream.shutdown(std::net::Shutdown::Write);
    let mut reply = String::new();
    let _ = stream.read_to_string(&mut reply);
    reply
}

#[test]
fn running_are_the_workspaces_whose_host_holds_its_lock() {
    let dir = hyperidle_domain::temp::TempDir::new().unwrap();
    let root = dir.path().join("support");
    assert!(running(&root).is_empty());
    let (a, lock_a) = host(&root, "Local");
    let (_, lock_b) = host(&root, "Local2");
    drop(lock_b);
    fs::create_dir(root.join("Empty")).unwrap();
    std::os::unix::fs::symlink(&a, root.join("Link")).unwrap();
    assert_eq!(running(&root), [a]);
    drop(lock_a);
    assert!(running(&root).is_empty());
    // The first release kept its workspace in the support folder itself.
    let lock = File::create(root.join("host.lock")).unwrap();
    lock.lock().unwrap();
    assert_eq!(running(&root), [root.clone()]);
}

#[test]
fn one_icon_however_many_run_and_it_goes_with_the_last() {
    let dir = hyperidle_domain::temp::TempDir::new().unwrap();
    let root = dir.path().to_path_buf();
    let (_, first) = host(&root, "Local");
    let icon = Icon::claim(&root).unwrap();
    assert!(Icon::claim(&root).is_none());
    let (done, gone) = mpsc::channel();
    let (heard, words) = mpsc::channel();
    thread::spawn(move || {
        icon.watch(
            &Stop::default(),
            Some(|w: &str| {
                heard.send(w.to_owned()).unwrap();
                Some(format!("echo:{w}"))
            }),
        );
        done.send(()).unwrap();
    });
    // A second start only tells the icon to look again.
    let (_, second) = host(&root, "Shared");
    assert!(Icon::claim(&root).is_none());
    assert_eq!(say(&root, "after"), "echo:after");
    assert_eq!(words.recv_timeout(SOON).unwrap(), "after");
    drop(first);
    assert_eq!(say(&root, "still"), "echo:still");
    assert_eq!(words.recv_timeout(SOON).unwrap(), "still");
    assert!(gone.try_recv().is_err());
    drop(second);
    gone.recv_timeout(SOON).unwrap();
    assert!(!socket(&root).exists());
    assert!(Icon::claim(&root).is_some());
}

#[test]
fn a_killed_icon_leaves_a_socket_the_next_one_takes_over() {
    let dir = hyperidle_domain::temp::TempDir::new().unwrap();
    drop(UnixListener::bind(socket(dir.path())).unwrap());
    let _icon = Icon::claim(dir.path()).unwrap();
    UnixStream::connect(socket(dir.path())).unwrap();
}

#[test]
fn stop_closes_windows_first_and_happens_once() {
    let dir = hyperidle_domain::temp::TempDir::new().unwrap();
    let root = dir.path();
    let (a, lock_a) = host(root, "Local");
    let (b, lock_b) = host(root, "Local2");
    let window = File::create(a.join("window.lock")).unwrap();
    window.lock().unwrap();
    let hosts = Mutex::new(vec![(a.clone(), lock_a), (b.clone(), lock_b)]);
    let stop = Stop::default();
    let calls = AtomicUsize::new(0);
    let ran = stop.run(
        root,
        SOON,
        || drop(window),
        |profile| {
            calls.fetch_add(1, Ordering::SeqCst);
            assert!(locked(&profile.join("window.lock")), "no window meanwhile");
            // Pressed again while stopping.
            assert!(!stop.run(root, SOON, || panic!("closed twice"), |_| true));
            hosts.lock().unwrap().retain(|(p, _)| p != profile);
            true
        },
    );
    assert!(ran);
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert!(running(root).is_empty());
    assert!(stop.pressed());
}

#[test]
fn a_window_that_stays_open_keeps_its_workspace_and_stop_works_again() {
    let dir = hyperidle_domain::temp::TempDir::new().unwrap();
    let root = dir.path();
    let (a, _lock) = host(root, "Local");
    let window = File::create(a.join("window.lock")).unwrap();
    window.lock().unwrap();
    let stop = Stop::default();
    assert!(stop.run(
        root,
        Duration::ZERO,
        || {},
        |_| panic!("stopped under a window")
    ));
    assert!(!stop.pressed());
    drop(window);
    let calls = AtomicUsize::new(0);
    stop.run(
        root,
        SOON,
        || {},
        |_| {
            calls.fetch_add(1, Ordering::SeqCst);
            true
        },
    );
    until(|| calls.load(Ordering::SeqCst) == 1);
}

#[test]
fn looking_and_watching_never_block_starting() {
    let dir = hyperidle_domain::temp::TempDir::new().unwrap();
    let root = dir.path().to_path_buf();
    let profile = root.join("Local");
    fs::create_dir_all(&profile).unwrap();
    let lock_path = profile.join("host.lock");
    File::create(&lock_path).unwrap();

    // Keep one other host running so watch() stays alive across all stop/start cycles.
    let (_anchor_dir, anchor_lock) = host(&root, "Anchor");
    let icon = Icon::claim(&root).unwrap();
    let stop_flag = Arc::new(AtomicBool::new(false));

    let watcher = thread::spawn(move || {
        icon.watch(&Stop::default(), None::<fn(&str) -> Option<String>>);
    });

    // Tight observer loop calling locked() and running() concurrently.
    let sf = stop_flag.clone();
    let r = root.clone();
    let lp = lock_path.clone();
    let observer = thread::spawn(move || {
        while !sf.load(Ordering::Relaxed) {
            let _ = locked(&lp);
            let _ = running(&r);
        }
    });

    // Rapid exclusive try_lock() stop/start cycles must never be refused.
    for i in 0..5_000 {
        let f = File::options()
            .read(true)
            .write(true)
            .open(&lock_path)
            .unwrap();
        assert!(
            f.try_lock().is_ok(),
            "host try_lock failed on iteration {i} while icon watched"
        );
        let f = Lock(f);
        if i % 250 == 0 {
            let _ = UnixStream::connect(socket(&root));
        }
        drop(f);
    }

    stop_flag.store(true, Ordering::Relaxed);
    observer.join().unwrap();
    drop(anchor_lock);
    watcher.join().unwrap();
}

#[test]
fn a_workspace_starting_during_stop_keeps_open_and_stop_working() {
    let dir = hyperidle_domain::temp::TempDir::new().unwrap();
    let root = dir.path();
    let (a, lock_a) = host(root, "Local");
    let hosts = Mutex::new(vec![(a, lock_a)]);
    let stop = Stop::default();
    let started_during_stop = Mutex::new(None);
    assert!(stop.run(
        root,
        SOON,
        || {},
        |profile| {
            hosts.lock().unwrap().retain(|(p, _)| p != profile);
            // A second workspace starts while the first is stopping.
            *started_during_stop.lock().unwrap() = Some(host(root, "Local2"));
            true
        },
    ));
    assert!(
        !stop.pressed(),
        "Stop stayed latched even though a new workspace is running"
    );
    let stopped_second = AtomicUsize::new(0);
    assert!(stop.run(
        root,
        SOON,
        || {},
        |profile| {
            stopped_second.fetch_add(1, Ordering::SeqCst);
            if started_during_stop
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(|(p, _)| p == profile)
            {
                *started_during_stop.lock().unwrap() = None;
            }
            true
        },
    ));
    assert_eq!(stopped_second.load(Ordering::SeqCst), 1);
    assert!(stop.pressed());
    // A new host arriving after a completed stop resets it.
    stop.clear_stopped();
    assert!(!stop.pressed());
}

#[test]
fn menu_socket_is_private_and_refuses_symlink_lock() {
    let dir = hyperidle_domain::temp::TempDir::new().unwrap();
    let root = dir.path();
    let target = root.join("elsewhere");
    fs::write(&target, "").unwrap();
    std::os::unix::fs::symlink(&target, root.join("menu-bar.lock")).unwrap();
    assert!(Icon::claim(root).is_none());
    fs::remove_file(root.join("menu-bar.lock")).unwrap();

    let _icon = Icon::claim(root).unwrap();
    let mode = fs::symlink_metadata(socket(root))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(
        mode & 0o077,
        0,
        "menu-bar.sock should be 0600, got {mode:o}"
    );
    assert!(Icon::claim_running(root).is_none());
}

#[test]
fn a_line_about_the_app_goes_to_the_log_written_last_a_running_workspace_first() {
    let temp = hyperidle_domain::temp::TempDir::new().unwrap();
    let root = temp.path();
    let [first, second] = ["First", "Second"].map(|name| {
        let profile = root.join(name);
        fs::create_dir_all(profile.join("logs")).unwrap();
        fs::write(profile.join("workspace-id"), name).unwrap();
        profile
    });
    fs::create_dir(root.join(".update")).unwrap();
    fs::write(second.join("logs/server.log"), "").unwrap();
    super::log(root, "one");
    assert_eq!(
        fs::read_to_string(second.join("logs/server.log")).unwrap(),
        "one\n"
    );
    let (_, _lock) = host(root, "First");
    super::log(root, "two");
    assert_eq!(
        fs::read_to_string(first.join("logs/server.log")).unwrap(),
        "two\n"
    );
}

#[test]
fn a_dropped_icon_can_be_claimed_again_even_with_a_copy_of_its_lock_open() {
    let dir = hyperidle_domain::temp::TempDir::new().unwrap();
    let icon = Icon::claim(dir.path()).unwrap();
    // A program another thread is starting has every open file until it runs.
    let _copy = icon.lock.0.try_clone().unwrap();
    drop(icon);
    assert!(Icon::claim(dir.path()).is_some());
}
