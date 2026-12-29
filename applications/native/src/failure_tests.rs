use super::*;

fn words(
    shown: &MessageDialog,
) -> (
    String,
    String,
    Vec<String>,
    usize,
    Option<usize>,
    MessageKind,
) {
    let buttons = shown.effective_buttons();
    let default = buttons
        .iter()
        .position(|b| b.role() == rune::MessageButtonRole::Default)
        .unwrap();
    let cancel = buttons
        .iter()
        .position(|b| b.role() == rune::MessageButtonRole::Cancel);
    (
        shown.message.clone(),
        shown.detail.clone().unwrap_or_default(),
        buttons.iter().map(|b| b.label().to_owned()).collect(),
        default,
        cancel,
        shown.kind,
    )
}

#[test]
fn each_failure_says_the_old_words_with_the_old_buttons() {
    use MessageKind::Error;
    let newer = |backup| StartFailure::Newer {
        folder: "/w".into(),
        backup,
    };
    let migration = StartFailure::Migration {
        error: "bad sql".into(),
        data: "/w/postgres".into(),
    };
    for (failure, message, detail, first, default, cancel) in [
        (
            StartFailure::Locked,
            "Database is locked by another process.",
            "Close other instances of HyperIdle and try again.",
            "Retry",
            0,
            Some(1),
        ),
        (
            newer(true),
            "This database was used with a newer version of HyperIdle.",
            "Update HyperIdle, or restore a backup made before the upgrade.\n\nBackups folder: /w",
            "Open Backups Folder",
            1,
            Some(0),
        ),
        (
            newer(false),
            "This database was used with a newer version of HyperIdle.",
            "Update HyperIdle to open this database. No local backups were found.",
            "Open Backups Folder",
            1,
            Some(0),
        ),
        (
            migration,
            "Database migration failed.",
            "bad sql\n\nYour data is safe.",
            "Open Logs",
            1,
            Some(0),
        ),
        (
            StartFailure::ServerFailed("gone".into()),
            "Server failed to start.",
            "gone",
            "Open Logs",
            1,
            Some(0),
        ),
        (
            StartFailure::ServerSilent,
            "Server not responding.",
            "The server did not start within 30 seconds.",
            "Open Logs",
            1,
            Some(0),
        ),
        (
            StartFailure::Mismatch("Please update".into()),
            "Version mismatch.",
            "Please update",
            "Open Logs",
            1,
            Some(0),
        ),
        (
            StartFailure::RemoteSilent("no answer".into()),
            "Remote server not responding.",
            "no answer",
            "Open Logs",
            1,
            Some(0),
        ),
    ] {
        assert_eq!(
            words(&dialog(&failure)),
            (
                message.into(),
                detail.into(),
                vec![first.into(), "Quit".into()],
                default,
                cancel,
                Error
            )
        );
    }
    assert_eq!(
        words(&crash_dialog("boom", Path::new("/w/logs"))),
        (
            "HyperIdle encountered an unexpected error".into(),
            "boom\n\nCheck logs at /w/logs".into(),
            vec!["OK".into()],
            0,
            None,
            Error
        )
    );
}

#[test]
fn the_first_button_does_what_it_says_and_quit_does_nothing() {
    let profile = Path::new("/w");
    let opened = |failure: &StartFailure, pressed| {
        let (open, retry) = answer(failure, pressed, profile);
        let open: Vec<String> = open
            .iter()
            .map(|args| args.join(OsStr::new(" ")).to_string_lossy().into_owned())
            .collect();
        (open, retry)
    };
    let none: Vec<String> = vec![];
    assert_eq!(opened(&StartFailure::Locked, Some(0)), (none.clone(), true));
    let newer = StartFailure::Newer {
        folder: "/w".into(),
        backup: false,
    };
    assert_eq!(opened(&newer, Some(0)), (vec!["/w".into()], false));
    let migration = StartFailure::Migration {
        error: String::new(),
        data: "/w/postgres".into(),
    };
    assert_eq!(
        opened(&migration, Some(0)),
        (vec!["/w/logs".into(), "-R /w/postgres".into()], false)
    );
    assert_eq!(
        opened(&StartFailure::ServerSilent, Some(0)),
        (vec!["/w/logs".into()], false)
    );
    for failure in [StartFailure::Locked, newer, migration] {
        for pressed in [Some(1), None] {
            assert_eq!(opened(&failure, pressed), (none.clone(), false));
        }
    }
}

#[test]
fn the_crash_box_says_every_line_and_quote_of_the_error() {
    assert_eq!(in_box(b"a\xffb"), "a�b");
    let said = in_box(b"first \"quoted\"\nsecond\0 line");
    assert_eq!(
        words(&crash_dialog(&said, Path::new("/w/logs"))).1,
        "first \"quoted\"\nsecond line\n\nCheck logs at /w/logs"
    );
}

#[test]
fn a_crash_logs_nothing_quoted_or_past_the_first_line() {
    assert_eq!(private("plain reason\nsecret"), "plain reason");
    assert_eq!(
        private(r#"called `Result::unwrap()` on an `Err` value: "a \"secret\" text""#),
        "called `Result::unwrap()` on an `Err` value: …"
    );
    assert_eq!(
        private("byte index 1 is not a char boundary; it is inside 'é' (bytes 0..2) of `é secret`"),
        "byte index 1 is not a char boundary"
    );
    assert_eq!(
        private("begin <= end (5 <= 2) when slicing `private message`"),
        "begin <= end (5 <= 2)"
    );
    assert_eq!(private("with\0nul\rand\tctrl"), "withnulandctrl");
    assert_eq!(private(&"x".repeat(900)).len(), 300);
}

#[test]
fn panic_hook_handles_concurrent_worker_drop_and_long_panics_without_hanging() {
    if let Ok(mode) = env::var("HI_PANIC_MODE") {
        catch_crashes();
        if let Ok(profile) = env::var("HI_PANIC_PROFILE") {
            watch(Path::new(&profile));
        }
        match mode.as_str() {
            "two-threads" => {
                let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
                let b = barrier.clone();
                std::thread::spawn(move || {
                    b.wait();
                    panic!("thread-b boom");
                });
                barrier.wait();
                panic!("thread-a boom");
            }
            "while-logging" => {
                std::thread::spawn(|| {
                    for _ in 0..200 {
                        window_error("writing log");
                    }
                });
                window_error("writing log");
                panic!("crash while logging");
            }
            "worker" => {
                std::thread::spawn(|| panic!("worker boom"));
                std::thread::sleep(Duration::from_secs(30));
            }
            "drop" => {
                struct Boom;
                impl Drop for Boom {
                    fn drop(&mut self) {
                        panic!("drop boom");
                    }
                }
                let _b = Boom;
            }
            "long-multiline" => {
                let huge = format!("{}\nsecret line\0with nul", "a".repeat(20_000));
                panic!("{huge}");
            }
            _ => {}
        }
        return;
    }

    let dir = hyperidle_domain::temp::TempDir::new().unwrap();
    let profile = dir.path().join("Local");
    std::fs::create_dir(&profile).unwrap();
    for mode in [
        "two-threads",
        "while-logging",
        "worker",
        "drop",
        "long-multiline",
    ] {
        let out = Command::new(env::current_exe().unwrap())
            .args([
                "--exact",
                "failure::tests::panic_hook_handles_concurrent_worker_drop_and_long_panics_without_hanging",
                "--nocapture",
            ])
            .env("HI_PANIC_MODE", mode)
            .env("HI_PANIC_PROFILE", &profile)
            .env("HYPERIDLE_NO_DIALOG", "1")
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1), "mode={mode}");
        let stderr = String::from_utf8_lossy(&out.stderr);
        let fatals: Vec<_> = stderr
            .lines()
            .filter(|l| l.starts_with("FATAL (uncaught exception):"))
            .collect();
        assert_eq!(fatals.len(), 1, "mode={mode} stderr={stderr}");
        if mode == "long-multiline" {
            assert!(!stderr.contains("secret line"), "{stderr}");
            assert!(fatals[0].len() < 420, "too long: {}", fatals[0].len());
        }
    }
}
