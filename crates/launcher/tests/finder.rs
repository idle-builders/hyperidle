use std::{fs, os::unix::fs::PermissionsExt, process::Command};

#[test]
fn finder_opens_onboarding_before_starting_any_host() {
    let home = hyperidle_domain::temp::TempDir::new().unwrap();
    let contents = home.path().join("Contents");
    let bin = contents.join("MacOS");
    fs::create_dir_all(&bin).unwrap();
    fs::write(contents.join("Info.plist"), "").unwrap();
    let launcher = bin.join("hyperidle");
    fs::copy(env!("CARGO_BIN_EXE_hyperidle"), &launcher).unwrap();
    let window = bin.join("hyperidle-native");
    fs::write(&window, "#!/bin/sh\nprintf '%s\\n' \"$@\"").unwrap();
    fs::set_permissions(&window, fs::Permissions::from_mode(0o755)).unwrap();
    let name = if cfg!(feature = "distribution") {
        "HyperIdle Native"
    } else {
        "HyperIdle Development"
    };
    let root = home.path().join("Library/Application Support").join(name);
    for (args, flag) in [(&[][..], "--welcome"), (&["login"][..], "--login")] {
        let output = Command::new(&launcher)
            .args(args)
            .env("HOME", home.path())
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8(output.stdout).unwrap(),
            format!("{flag}\n{}\n", root.display())
        );
    }
    assert!(!root.exists());
}

#[test]
fn a_stopped_workspace_stays_stopped_until_it_really_starts() {
    let home = hyperidle_domain::temp::TempDir::new().unwrap();
    let path = home.path().canonicalize().unwrap().join("workspace");
    fs::create_dir(&path).unwrap();
    fs::write(path.join("workspace-id"), "demo").unwrap();
    // No host here: anything that tries to start one fails.
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_hyperidle"))
            .arg(args[0])
            .arg(&path)
            .args(&args[1..])
            .env("HYPERIDLE_BIN_DIR", home.path())
            .status()
            .unwrap()
            .success()
    };
    let stopped = path.join("stopped");
    assert!(!run(&["resume"]), "a workspace left running is started");

    // A stop that fails leaves the workspace running, so login must still start it.
    let lock = path.join("host.lock");
    fs::create_dir(&lock).unwrap();
    assert!(!run(&["stop"]));
    assert!(!stopped.exists());
    fs::remove_dir(&lock).unwrap();

    assert!(run(&["stop"]));
    assert!(stopped.exists());
    assert!(run(&["resume"]), "login leaves it stopped");
    assert!(!run(&["start"]));
    assert!(!run(&["join", "https://team.example"]));
    assert!(stopped.exists(), "neither started it");

    fs::remove_file(&stopped).unwrap();
    fs::write(path.join("signed-out"), "").unwrap();
    assert!(
        run(&["resume"]),
        "login leaves a signed-out workspace alone"
    );
}
