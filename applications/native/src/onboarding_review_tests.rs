use super::*;
use rune::{Env, Runtime};
use std::os::unix::fs::{PermissionsExt, symlink};

const ID_A: &str = "550e8400-e29b-41d4-a716-446655440000";

fn sample_account() -> Account {
    Account {
        address: "https://team.example.org".into(),
        team: "global".into(),
        person: "ada".into(),
        key: "person-key".into(),
    }
}

#[test]
fn stale_presses_are_ignored_across_onboarding_steps() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("support");
    let mut s = crate::initial(root.clone());
    let mut w = Welcome::new(&root);
    let (_tx, rx) = mpsc::channel();
    w.step = Step::Opening;
    w.updates = Some(rx);
    s.navigation.welcome = Some(w);

    // Stale Create / Existing / Back / Cancel during Opening must not replace the worker or step.
    open(&mut s, Choice::Create);
    assert!(matches!(
        s.navigation.welcome.as_ref().unwrap().step,
        Step::Opening
    ));
    assert!(!root.exists());
    leave_form(&mut s);
    cancel_sign_in(&mut s);
    assert!(matches!(
        s.navigation.welcome.as_ref().unwrap().step,
        Step::Opening
    ));
    assert!(s.navigation.welcome.as_ref().unwrap().updates.is_some());

    // Cross-step submit: Address submit must not fire during Company, and vice versa.
    let (cancel, _cancel_rx) = oneshot::channel();
    let (company_tx, mut company_rx) = oneshot::channel();
    s.navigation.welcome.as_mut().unwrap().step = Step::Company(cancel, company_tx);
    s.company.text = "Studio".into();
    submit(&mut s, false);
    assert!(matches!(
        s.navigation.welcome.as_ref().unwrap().step,
        Step::Company(..)
    ));
    assert_eq!(
        company_rx.try_recv(),
        Err(oneshot::error::TryRecvError::Empty)
    );

    // Cancel is ignored on Company; only Back leaves Company.
    cancel_sign_in(&mut s);
    assert!(matches!(
        s.navigation.welcome.as_ref().unwrap().step,
        Step::Company(..)
    ));

    // Stale Company submit must not fire on Address.
    s.navigation.welcome.as_mut().unwrap().step = Step::Address;
    s.name.text = "http://insecure.example".into();
    submit(&mut s, true);
    assert!(s.notice.is_none());
    assert!(matches!(
        s.navigation.welcome.as_ref().unwrap().step,
        Step::Address
    ));
}

#[test]
fn failed_shared_save_cleans_up_reserved_profile_so_discover_lists_no_ghost() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("support");
    let err = save_shared_with(&root, sample_account(), |path, identity, _| {
        // Mirror hyperidle_profile::save writing markers before Keychain put fails.
        fs::write(path.join("workspace-id"), ID_A)?;
        fs::write(
            path.join("joined.json"),
            format!(
                r#"{{"id":"{ID_A}","address":"{}","team":"{}","person":"{}"}}"#,
                identity.address, identity.team, identity.person
            ),
        )?;
        for name in ["workspace-id", "joined.json"] {
            fs::set_permissions(path.join(name), fs::Permissions::from_mode(0o600))?;
        }
        Err(std::io::Error::other("keychain denied"))
    })
    .unwrap_err();
    assert!(err.contains("Keychain"));
    assert!(!root.join("Shared").exists());
    assert!(discover(&root).is_empty());
}

#[test]
fn poll_drains_coalesced_company_and_error_and_reports_join_on_disconnect() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("support");
    let mut s = crate::initial(root.clone());
    let mut w = Welcome::new(&root);
    let (updates, rx) = mpsc::channel();
    let (cancel, _cancel_rx) = oneshot::channel();
    w.step = Step::SigningIn(cancel);
    w.updates = Some(rx);
    s.navigation.welcome = Some(w);
    let mut rt = Runtime::new(s, crate::view, (720., 580.), Env::new(false, 2.));

    let (company, _rx) = oneshot::channel();
    updates.send(Ok(Update::Company(company))).unwrap();
    drop(updates);
    rt.update(|s, tx| assert!(poll(s, tx)));
    assert!(matches!(
        rt.state.navigation.welcome.as_ref().unwrap().step,
        Step::Address
    ));
    assert_eq!(rt.state.notice, Some(JOIN));
    assert!(
        rt.state
            .navigation
            .welcome
            .as_ref()
            .unwrap()
            .updates
            .is_none()
    );
}

#[test]
fn opened_while_window_hidden_propagates_visibility_and_clears_welcome() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("support");
    let local = root.join("Local");
    fs::create_dir_all(&local).unwrap();
    fs::set_permissions(&local, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(local.join("workspace-id"), ID_A).unwrap();
    fs::write(local.join("key"), "secret").unwrap();
    let lock = WindowLock::acquire(&local).unwrap();

    let mut s = crate::initial(root.clone());
    let mut w = Welcome::new(&root);
    let (updates, rx) = mpsc::channel();
    w.step = Step::Opening;
    w.updates = Some(rx);
    s.navigation.welcome = Some(w);
    let mut rt = Runtime::new(s, crate::view, (720., 580.), Env::new(false, 2.));

    updates
        .send(Ok(Update::Opened(local.clone(), lock)))
        .unwrap();
    rt.update(|s, tx| {
        tx.window_hidden = true;
        assert!(poll(s, tx));
    });
    assert!(rt.state.navigation.welcome.is_none());
    assert_eq!(rt.state.profile, local);
    assert!(rt.state.commands.is_some());
}

#[test]
fn save_last_sets_private_mode_and_survives_stale_temp_files() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path();
    fs::write(
        root.join(format!(".last-{}-0", std::process::id())),
        "stale",
    )
    .unwrap();
    save_last(root, ID_A).unwrap();
    let last = root.join("last-workspace");
    assert_eq!(fs::read_to_string(&last).unwrap(), ID_A);
    assert_eq!(
        fs::symlink_metadata(&last).unwrap().permissions().mode() & 0o777,
        0o600
    );
}

#[test]
fn reserve_and_resume_handle_symlink_roots_and_duplicate_workspace_ids() {
    let home = tempfile::tempdir().unwrap();
    let real = home.path().join("real");
    fs::create_dir(&real).unwrap();
    let link = home.path().join("link");
    symlink(&real, &link).unwrap();
    assert!(reserve(&link, "Local").is_err());
    assert!(reserve(Path::new("/"), "Local").is_err());
    assert!(reserve(&real.join("..").join("real"), "Local").is_err());

    // Duplicate workspace-id across two profiles must refuse to auto-resume.
    for name in ["Local", "Local2"] {
        let dir = real.join(name);
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("workspace-id"), ID_A).unwrap();
        fs::write(dir.join("key"), "secret").unwrap();
    }
    fs::write(real.join("last-workspace"), ID_A).unwrap();
    let mut state = crate::initial(real.clone());
    state.navigation.welcome = Some(Welcome::new(&real));
    crate::setup(&mut state, std::sync::Arc::new(|| {}));
    assert!(matches!(
        state.navigation.welcome.unwrap().step,
        Step::Choose
    ));
}
