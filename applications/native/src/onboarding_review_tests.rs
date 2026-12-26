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
    assert_eq!(
        err,
        "The keychain is unavailable, so your key cannot be kept."
    );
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

#[test]
fn rejoining_preserves_the_matching_profile_and_drafts() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path();
    let profile = reserve(root, "Shared").unwrap();
    let data = serde_json::json!({"id": ID_A,"address":"https://team.example.org","team":"global","person":"ada"});
    for (name, value) in [
        ("workspace-id", ID_A.to_owned()),
        ("joined.json", data.to_string()),
        ("draft", "hello".into()),
    ] {
        let file = profile.join(name);
        fs::write(&file, value).unwrap();
        fs::set_permissions(file, fs::Permissions::from_mode(0o600)).unwrap();
    }
    assert_eq!(
        save_shared_with(root, sample_account(), |_, _, _| Ok(())).unwrap(),
        profile
    );
    assert!(
        save_shared_with(root, sample_account(), |_, _, _| Err(
            std::io::Error::other("locked")
        ))
        .is_err()
    );
    for other in [
        Account {
            person: "bo".into(),
            ..sample_account()
        },
        Account {
            team: "other".into(),
            ..sample_account()
        },
        Account {
            address: "https://elsewhere.example".into(),
            ..sample_account()
        },
    ] {
        assert_ne!(
            save_shared_with(root, other, |_, _, _| Ok(())).unwrap(),
            profile
        );
    }
    assert_eq!(fs::read_to_string(profile.join("draft")).unwrap(), "hello");

    // Duplicate matching profiles must fail renewal without calling save or creating another profile.
    let dup = reserve(root, "Shared").unwrap();
    for (name, value) in [
        ("workspace-id", "550e8400-e29b-41d4-a716-446655440001"),
        (
            "joined.json",
            r#"{"id":"550e8400-e29b-41d4-a716-446655440001","address":"https://team.example.org","team":"global","person":"ada"}"#,
        ),
    ] {
        let file = dup.join(name);
        fs::write(&file, value).unwrap();
        fs::set_permissions(file, fs::Permissions::from_mode(0o600)).unwrap();
    }
    let before = discover(root).len();
    let mut called = false;
    let err = save_shared_with(root, sample_account(), |_, _, _| {
        called = true;
        Ok(())
    })
    .unwrap_err();
    assert!(err.contains("Multiple"));
    assert!(!called);
    assert_eq!(discover(root).len(), before);
}

#[test]
fn shared_host_lock_probe_does_not_mark_stopped_workspace_as_running() {
    let root = tempfile::tempdir().unwrap();
    let dir = reserve(root.path(), "Local").unwrap();
    fs::write(dir.join("workspace-id"), ID_A).unwrap();
    fs::write(dir.join("key"), "demo").unwrap();
    let lock = fs::File::create(dir.join("host.lock")).unwrap();

    // A concurrent shared probe (like another window's list()) must not look like a running host.
    lock.lock_shared().unwrap();
    assert!(!list(root.path())[0].running);
    lock.unlock().unwrap();

    // An exclusive host lock must still be detected as running.
    lock.lock().unwrap();
    assert!(list(root.path())[0].running);
}

#[test]
fn offline_switching_is_not_trapped_by_open_modal_edit_or_unsaved_composer() {
    let root = tempfile::tempdir().unwrap();
    let dir = reserve(root.path(), "Local").unwrap();
    fs::write(dir.join("workspace-id"), ID_A).unwrap();
    fs::write(dir.join("key"), "demo").unwrap();

    let open_finder = |setup_case: fn(&mut State, &mut Tx)| {
        let mut state = crate::initial(root.path().to_owned());
        let mut welcome = Welcome::new(root.path());
        let (tx, rx) = mpsc::channel();
        welcome.updates = Some(rx);
        welcome.step = Step::Opening;
        state.navigation.welcome = Some(welcome);
        tx.send(Ok(Update::Opened(
            dir.clone(),
            WindowLock::acquire(&dir).unwrap(),
        )))
        .unwrap();
        let mut rt = Runtime::new(state, crate::view, (720., 580.), Env::new(false, 2.));
        rt.update(|s, tx| {
            assert!(poll(s, tx));
            s.status = Ok(crate::app::Session {
                user: "ada".into(),
                link: crate::local::Connection {
                    workspace: ID_A.into(),
                    boot: ID_A.into(),
                    endpoint: crate::local::Endpoint::Local(1),
                    key: "demo".into(),
                },
            });
            setup_case(s, tx);
            let offline = Err("Offline");
            s.suspend_conversation(&offline);
            s.suspend_you(&offline);
            s.suspend_reader();
            s.suspend_screens();
            s.suspend_composer(&offline);
            s.suspend_message_edit(&offline);
            s.status = offline;
        });
        rt.frame(1. / 60.);
        let [x, y, w, h] = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("workspaces") && !e.exiting)
            .expect("missing workspaces button")
            .rect;
        rt.pointer_down(x + w / 2., y + h / 2.);
        rt.pointer_up(x + w / 2., y + h / 2.);
        rt.frame(1. / 60.);
        rt
    };

    // 1. Open New Conversation modal when workspace goes offline -> must still be able to switch.
    let rt = open_finder(|s, tx| {
        s.open_conversation(tx);
        assert!(s.conversation.open);
    });
    assert!(
        rt.state.navigation.welcome.is_some(),
        "offline workspace with open conversation modal must allow switching"
    );
    assert!(WindowLock::acquire(&dir).is_ok());

    // 2. Composer with SAVE_FAILED when workspace goes offline -> must still be able to switch.
    let rt = open_finder(|s, _| {
        s.open_composer("t1");
        let scope = s.status.as_ref().unwrap().scope("t1");
        fs::write(s.profile.join("thread-drafts"), "block").unwrap();
        s.seed_question(scope, "unsaved".into());
        assert!(s.composer.unsaved());
    });
    assert!(
        rt.state.navigation.welcome.is_some(),
        "offline workspace with unsaved composer must allow switching"
    );
    assert!(WindowLock::acquire(&dir).is_ok());
}

#[test]
fn stopping_step_ignores_stale_actions_and_updates_current_and_refresh() {
    let root = tempfile::tempdir().unwrap();
    let a = reserve(root.path(), "Local").unwrap();
    let b = reserve(root.path(), "Local").unwrap();
    let id_b = "550e8400-e29b-41d4-a716-446655440001";
    for (dir, id) in [(&a, ID_A), (&b, id_b)] {
        fs::write(dir.join("workspace-id"), id).unwrap();
        fs::write(dir.join("key"), "demo").unwrap();
    }
    let lock_a = fs::File::create(a.join("host.lock")).unwrap();
    lock_a.lock().unwrap();

    let mut state = crate::initial(root.path().to_owned());
    let mut w = Welcome::new(root.path());
    w.current = Some(a.clone());
    let (tx, rx) = mpsc::channel();
    w.step = Step::Stopping;
    w.updates = Some(rx);
    state.navigation.welcome = Some(w);

    // Stale open, stop, back, and cancel must be ignored while stopping.
    open(&mut state, Choice::Create);
    stop(&mut state, a.clone(), None);
    leave_form(&mut state);
    cancel_sign_in(&mut state);
    assert!(matches!(
        state.navigation.welcome.as_ref().unwrap().step,
        Step::Stopping
    ));

    // Update::Stopped for a different workspace keeps w.current; for w.current clears it.
    let mut rt = Runtime::new(state, crate::view, (720., 580.), Env::new(false, 2.));
    tx.send(Ok(Update::Stopped(b.clone()))).unwrap();
    rt.update(|s, tx| assert!(poll(s, tx)));
    assert_eq!(
        rt.state.navigation.welcome.as_ref().unwrap().current,
        Some(a.clone())
    );
    assert!(matches!(
        rt.state.navigation.welcome.as_ref().unwrap().step,
        Step::Choose
    ));

    let (tx2, rx2) = mpsc::channel();
    rt.update(|s, _| {
        let w = s.navigation.welcome.as_mut().unwrap();
        w.step = Step::Stopping;
        w.updates = Some(rx2);
    });
    drop(lock_a);
    tx2.send(Ok(Update::Stopped(a.clone()))).unwrap();
    rt.update(|s, tx| assert!(poll(s, tx)));
    let w = rt.state.navigation.welcome.as_ref().unwrap();
    assert!(w.current.is_none());
    assert!(w.list.iter().all(|row| !row.running));

    // Periodic refresh while visible picks up an external start; hidden skips refresh.
    let lock_b = fs::File::create(b.join("host.lock")).unwrap();
    lock_b.lock().unwrap();
    rt.update(|s, tx| {
        s.navigation.welcome.as_mut().unwrap().refresh = Instant::now() - Duration::from_secs(1);
        tx.window_hidden = true;
        assert!(!poll(s, tx));
    });
    assert!(
        rt.state
            .navigation
            .welcome
            .as_ref()
            .unwrap()
            .list
            .iter()
            .all(|row| !row.running)
    );
    rt.update(|s, tx| {
        tx.window_hidden = false;
        assert!(poll(s, tx));
    });
    assert!(
        rt.state
            .navigation
            .welcome
            .as_ref()
            .unwrap()
            .list
            .iter()
            .any(|row| row.path == b && row.running)
    );
}

#[test]
fn stop_with_enforces_window_lock_discovery_and_safe_last_workspace_cleanup() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path();
    let a = reserve(root, "Local").unwrap();
    let b = reserve(root, "Local").unwrap();
    let outside = home.path().join("Outside");
    fs::create_dir(&outside).unwrap();
    fs::set_permissions(&outside, fs::Permissions::from_mode(0o700)).unwrap();
    let id_b = "550e8400-e29b-41d4-a716-446655440001";
    for (dir, id) in [(&a, ID_A), (&b, id_b)] {
        fs::write(dir.join("workspace-id"), id).unwrap();
        fs::write(dir.join("key"), "demo").unwrap();
    }
    fs::write(outside.join("workspace-id"), id_b).unwrap();

    // 1. Undiscovered profile is refused before touching launcher.
    let mut ran = false;
    assert_eq!(
        stop_with(root, &outside, |_| {
            ran = true;
            true
        }),
        Err(STOP)
    );
    assert!(!ran);

    // 2. Profile open in another window (WindowLock held) is refused; last-workspace stays intact.
    save_last(root, ID_A).unwrap();
    let open_lock = WindowLock::acquire(&a).unwrap();
    let err = stop_with(root, &a, |_| {
        ran = true;
        true
    })
    .unwrap_err();
    assert!(err.contains("already open"));
    assert!(!ran);
    assert_eq!(
        fs::read_to_string(root.join("last-workspace")).unwrap(),
        ID_A
    );
    drop(open_lock);

    // 3. Failed launcher stop preserves last-workspace and releases WindowLock.
    assert_eq!(stop_with(root, &a, |_| false), Err(STOP));
    assert_eq!(
        fs::read_to_string(root.join("last-workspace")).unwrap(),
        ID_A
    );
    assert!(WindowLock::acquire(&a).is_ok());

    // 4. Stopping A while last-workspace points to B keeps B as startup workspace,
    //    and holds WindowLock throughout run_stop.
    save_last(root, id_b).unwrap();
    stop_with(root, &a, |p| {
        assert!(WindowLock::acquire(p).is_err());
        true
    })
    .unwrap();
    assert_eq!(
        fs::read_to_string(root.join("last-workspace")).unwrap(),
        id_b
    );
    assert!(WindowLock::acquire(&a).is_ok());

    // 5. Stopping A while last-workspace matches A clears last-workspace.
    save_last(root, ID_A).unwrap();
    stop_with(root, &a, |_| true).unwrap();
    assert!(!root.join("last-workspace").exists());

    // 6. Symlink last-workspace is never followed or deleted by stop_with.
    let target = home.path().join("target-id");
    fs::write(&target, ID_A).unwrap();
    symlink(&target, root.join("last-workspace")).unwrap();
    stop_with(root, &a, |_| true).unwrap();
    assert!(
        root.join("last-workspace")
            .symlink_metadata()
            .is_ok_and(|m| m.file_type().is_symlink())
    );
}

#[test]
fn sign_out_is_only_offered_on_joined_profiles_and_never_after_logout() {
    let root = tempfile::tempdir().unwrap();
    let path = reserve(root.path(), "Shared").unwrap();
    let local = reserve(root.path(), "Local").unwrap();
    fs::write(
        local.join("workspace-id"),
        "550e8400-e29b-41d4-a716-446655440001",
    )
    .unwrap();
    fs::write(local.join("key"), "demo").unwrap();
    for (name, value) in [
        ("workspace-id", ID_A),
        (
            "joined.json",
            r#"{"id":"550e8400-e29b-41d4-a716-446655440000","address":"https://team.example.org","team":"global","person":"ada"}"#,
        ),
    ] {
        let file = path.join(name);
        fs::write(&file, value).unwrap();
        fs::set_permissions(file, fs::Permissions::from_mode(0o600)).unwrap();
    }
    let buttons = || {
        let mut s = crate::initial(root.path().to_owned());
        s.navigation.welcome = Some(Welcome::new(root.path()));
        let mut rt = Runtime::new(s, crate::view, (720., 580.), Env::new(false, 2.));
        rt.frame(1. / 60.);
        rt.elements()
            .iter()
            .filter(|e| e.key.as_deref().is_some_and(|k| k.starts_with("sign-out-")))
            .count()
    };
    assert_eq!(buttons(), 1);
    let mut s = crate::initial(root.path().to_owned());
    s.navigation.welcome = Some(Welcome::new(root.path()));
    let mut stale = hyperidle_profile::joined_identity(&path).unwrap().unwrap();
    stale.person = "bo".to_owned();
    stop(&mut s, path.clone(), Some((ID_A.to_owned(), stale)));
    assert!(matches!(s.navigation.welcome.unwrap().step, Step::Choose));
    fs::write(path.join("signed-out"), "").unwrap();
    assert_eq!(buttons(), 0);
}

#[test]
fn signed_out_row_prefills_address_with_caret_at_end_skips_resume_and_detects_dangling_symlink() {
    let root = tempfile::tempdir().unwrap();
    let path = reserve(root.path(), "Shared").unwrap();
    for (name, value) in [
        ("workspace-id", ID_A),
        (
            "joined.json",
            r#"{"id":"550e8400-e29b-41d4-a716-446655440000","address":"https://team.example.org","team":"global","person":"ada"}"#,
        ),
    ] {
        let file = path.join(name);
        fs::write(&file, value).unwrap();
        fs::set_permissions(file, fs::Permissions::from_mode(0o600)).unwrap();
    }
    fs::write(path.join("signed-out"), "").unwrap();
    save_last(root.path(), ID_A).unwrap();

    // 1. resume() must not try to auto-open a signed-out workspace.
    let mut state = crate::initial(root.path().to_owned());
    state.navigation.welcome = Some(Welcome::new(root.path()));
    resume(&mut state);
    assert!(matches!(
        state.navigation.welcome.as_ref().unwrap().step,
        Step::Choose
    ));

    // 2. Clicking the signed-out row enters Step::Address with the address and caret at the end.
    let mut rt = Runtime::new(state, crate::view, (720., 580.), Env::new(false, 2.));
    rt.frame(1. / 60.);
    let [x, y, w, h] = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("workspace-0") && !e.exiting)
        .expect("missing workspace-0")
        .rect;
    rt.pointer_down(x + w / 2., y + h / 2.);
    rt.pointer_up(x + w / 2., y + h / 2.);
    rt.frame(1. / 60.);
    assert!(matches!(
        rt.state.navigation.welcome.as_ref().unwrap().step,
        Step::Address
    ));
    assert_eq!(rt.state.name.text, "https://team.example.org");
    assert_eq!(rt.state.name.focus, "https://team.example.org".len());

    // 3. A dangling symlink at `signed-out` must still be treated as signed-out by list().
    fs::remove_file(path.join("signed-out")).unwrap();
    symlink(root.path().join("missing-target"), path.join("signed-out")).unwrap();
    assert!(list(root.path())[0].signed_out);
}

#[test]
fn sign_out_holds_window_lock_uses_distinct_step_and_save_shared_revokes_unused_keys() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path();
    let shared = reserve(root, "Shared").unwrap();
    let data = serde_json::json!({
        "id": ID_A,
        "address": "https://team.example.org",
        "team": "global",
        "person": "ada"
    });
    for (name, value) in [
        ("workspace-id", ID_A.to_owned()),
        ("joined.json", data.to_string()),
    ] {
        let file = shared.join(name);
        fs::write(&file, value).unwrap();
        fs::set_permissions(file, fs::Permissions::from_mode(0o600)).unwrap();
    }

    // 1. stop_and_then must keep WindowLock held through the sign-out callback,
    //    and release it after a failed sign-out.
    let err = stop_and_then(
        root,
        &shared,
        |p| {
            assert!(WindowLock::acquire(p).is_err());
            true
        },
        |p| {
            assert!(
                WindowLock::acquire(p).is_err(),
                "WindowLock must remain held during sign-out"
            );
            Err(SIGN_OUT)
        },
    )
    .unwrap_err();
    assert_eq!(err, SIGN_OUT);
    assert!(WindowLock::acquire(&shared).is_ok());

    // 2. Step::SigningOut ignores stale presses and reports SIGN_OUT (not STOP) on disconnect.
    let mut state = crate::initial(root.to_owned());
    let mut w = Welcome::new(root);
    let (tx, rx) = mpsc::channel();
    w.step = Step::SigningOut;
    w.updates = Some(rx);
    state.navigation.welcome = Some(w);
    open(&mut state, Choice::Create);
    leave_form(&mut state);
    cancel_sign_in(&mut state);
    assert!(matches!(
        state.navigation.welcome.as_ref().unwrap().step,
        Step::SigningOut
    ));
    let mut rt = Runtime::new(state, crate::view, (720., 580.), Env::new(false, 2.));
    rt.frame(1. / 60.);
    drop(tx);
    rt.update(|s, tx| assert!(poll(s, tx)));
    assert!(matches!(
        rt.state.navigation.welcome.as_ref().unwrap().step,
        Step::Choose
    ));
    assert_eq!(rt.state.notice, Some(SIGN_OUT));

    // 3. save_shared_and_revoke revokes the replaced key on renewal, nothing on fresh rejoin,
    //    and revokes the new key on failed save (locked/Keychain/duplicate profiles).
    let mut revoked = Vec::new();
    let got = save_shared_and_revoke(
        root,
        sample_account(),
        |_, _, _| Ok(Some("old-key".into())),
        |server, key| {
            revoked.push((server.to_owned(), key.to_owned()));
            true
        },
    )
    .unwrap();
    assert_eq!(got, shared);
    assert_eq!(
        revoked,
        vec![("https://team.example.org".into(), "old-key".into())]
    );

    let mut none_revoked = Vec::new();
    save_shared_and_revoke(
        root,
        sample_account(),
        |_, _, _| Ok(None),
        |server, key| {
            none_revoked.push((server.to_owned(), key.to_owned()));
            true
        },
    )
    .unwrap();
    assert!(none_revoked.is_empty());

    let mut failed_revoked = Vec::new();
    let err = save_shared_and_revoke(
        root,
        sample_account(),
        |_, _, _| Err(std::io::Error::other("locked")),
        |server, key| {
            failed_revoked.push((server.to_owned(), key.to_owned()));
            true
        },
    )
    .unwrap_err();
    assert!(err.contains("Stop this workspace"));
    assert_eq!(
        failed_revoked,
        vec![("https://team.example.org".into(), "person-key".into())]
    );
}
