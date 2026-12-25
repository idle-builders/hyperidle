use std::{fs, os::unix::fs::PermissionsExt, process::Command};

#[test]
fn finder_opens_onboarding_before_starting_any_host() {
    let home = tempfile::tempdir().unwrap();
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
