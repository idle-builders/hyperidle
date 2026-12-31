use super::*;
use hyperidle_domain::Lock;
use std::{
    cell::RefCell,
    collections::HashMap,
    fs,
    os::unix::fs::{PermissionsExt, symlink},
};
#[derive(Default)]
struct Memory {
    items: RefCell<HashMap<String, Vec<u8>>>,
    fail_put: RefCell<bool>,
    fail_get: RefCell<bool>,
    fail_remove: RefCell<bool>,
}
impl Vault for Memory {
    fn remove(&self, id: &str) -> io::Result<()> {
        if *self.fail_remove.borrow() {
            return Err(io::Error::other("vault remove failed"));
        }
        self.items.borrow_mut().remove(id);
        Ok(())
    }
    fn put(&self, id: &str, bytes: &[u8]) -> io::Result<()> {
        if *self.fail_put.borrow() {
            return Err(io::Error::other("vault write failed"));
        }
        self.items.borrow_mut().insert(id.into(), bytes.to_vec());
        Ok(())
    }
    fn get(&self, id: &str) -> io::Result<Vec<u8>> {
        if *self.fail_get.borrow() {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "locked"));
        }
        self.items
            .borrow()
            .get(id)
            .cloned()
            .ok_or(io::ErrorKind::NotFound.into())
    }
}
fn write_private(path: &Path, bytes: &[u8]) {
    fs::write(path, bytes).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
}
fn member(address: &str) -> Identity {
    Identity {
        address: address.into(),
        team: "team".into(),
        person: "ada".into(),
    }
}
#[test]
fn isolated_rejoin() {
    let dir = hyperidle_domain::temp::TempDir::new().unwrap();
    let vault = Memory::default();
    let a = dir.path().join("a");
    let b = dir.path().join("b");
    let first = member("https://one.example");
    let other = member("https://two.example");
    bind(&a, &first, "first-key", &vault).unwrap();
    bind(&b, &other, "other-key", &vault).unwrap();
    let old = read(&a, &vault).unwrap().unwrap();
    assert_eq!(old.key, "first-key");
    assert_ne!(old.id, read(&b, &vault).unwrap().unwrap().id);
    assert!(bind(&a, &other, "wrong", &vault).is_err());
    assert!(
        bind(
            &a,
            &Identity {
                person: "bo".into(),
                ..member("https://one.example")
            },
            "wrong",
            &vault
        )
        .is_err()
    );
    assert!(
        bind(
            &a,
            &Identity {
                team: "other".into(),
                ..member("https://one.example")
            },
            "wrong",
            &vault
        )
        .is_err()
    );
    let lock = fs::File::open(a.join("host.lock")).unwrap();
    lock.try_lock().unwrap();
    assert!(bind(&a, &first, "wrong", &vault).is_err());
    lock.unlock().unwrap();
    assert_eq!(read(&a, &vault).unwrap().unwrap().key, "first-key");
    let draft = a.join("thread-drafts/sample/record.json");
    fs::create_dir_all(draft.parent().unwrap()).unwrap();
    fs::write(&draft, r#"{"text":"kept"}"#).unwrap();
    assert_eq!(
        bind(&a, &first, "next-key", &vault).unwrap().as_deref(),
        Some("first-key")
    );
    let saved = read(&a, &vault).unwrap().unwrap();
    assert_eq!((saved.id, saved.key), (old.id, "next-key".into()));
    assert_eq!(fs::read_to_string(&draft).unwrap(), r#"{"text":"kept"}"#);
    assert_eq!(read(&b, &vault).unwrap().unwrap().key, "other-key");
    for file in fs::read_dir(&a).unwrap() {
        let path = file.unwrap().path();
        if path.is_file() {
            assert!(!fs::read_to_string(path).unwrap().contains("-key"));
        }
    }
    assert!(read(&a, &Memory::default()).is_err());
    fs::copy(b.join("joined.json"), a.join("joined.json")).unwrap();
    assert!(read(&a, &vault).is_err());
}
#[test]
fn refuse_local_and_incomplete() {
    let dir = hyperidle_domain::temp::TempDir::new().unwrap();
    let a = dir.path();
    let vault = Memory::default();
    let who = member("https://example.org");
    fs::write(a.join("key"), "kept").unwrap();
    assert!(read(a, &vault).unwrap().is_none());
    assert!(bind(a, &who, "wrong", &vault).is_err());
    assert_eq!(fs::read_to_string(a.join("key")).unwrap(), "kept");
    assert!(vault.items.borrow().is_empty());
    fs::write(a.join("joined.json"), "{}").unwrap();
    assert!(read(a, &vault).is_err());
}

#[test]
fn rejoin_preserves_vault_on_tampered_metadata_and_recovers_after_failed_put() {
    let dir = hyperidle_domain::temp::TempDir::new().unwrap();
    let vault = Memory::default();
    let a = dir.path().join("a");
    let first = member("https://one.example");
    let other = member("https://two.example");
    bind(&a, &first, "first-key", &vault).unwrap();
    let original_json = fs::read(a.join("joined.json")).unwrap();
    let id = fs::read_to_string(a.join("workspace-id")).unwrap();

    // Tamper joined.json to claim another server while keeping workspace-id.
    let forged = json!({
        "id": id,
        "address": other.address,
        "team": other.team,
        "person": other.person,
    });
    write_private(&a.join("joined.json"), forged.to_string().as_bytes());
    assert!(read(&a, &vault).is_err());
    assert!(bind(&a, &other, "stolen-key", &vault).is_err());

    // Restoring joined.json proves the original vault key was preserved.
    write_private(&a.join("joined.json"), &original_json);
    assert_eq!(read(&a, &vault).unwrap().unwrap().key, "first-key");

    // Non-NotFound vault read errors must prevent overwriting the existing entry.
    *vault.fail_get.borrow_mut() = true;
    assert!(bind(&a, &first, "overwrite", &vault).is_err());
    *vault.fail_get.borrow_mut() = false;
    assert_eq!(read(&a, &vault).unwrap().unwrap().key, "first-key");

    // Failed initial vault write leaves a joined profile that recovers only for the same identity.
    let b = dir.path().join("b");
    *vault.fail_put.borrow_mut() = true;
    assert!(bind(&b, &first, "lost-key", &vault).is_err());
    *vault.fail_put.borrow_mut() = false;
    assert!(read(&b, &vault).is_err());
    assert!(bind(&b, &other, "wrong-identity", &vault).is_err());
    let pending_id = fs::read_to_string(b.join("workspace-id")).unwrap();
    bind(&b, &first, "recovered-key", &vault).unwrap();
    let recovered = read(&b, &vault).unwrap().unwrap();
    assert_eq!(recovered.id, pending_id);
    assert_eq!(recovered.key, "recovered-key");
}

#[test]
fn rejects_mixed_profiles_and_dangling_key_symlink() {
    let dir = hyperidle_domain::temp::TempDir::new().unwrap();
    let vault = Memory::default();
    let a = dir.path().join("a");
    let who = member("https://one.example");
    bind(&a, &who, "first-key", &vault).unwrap();

    // Dangling symlink at `key` must be rejected by both read and bind.
    symlink(dir.path().join("missing"), a.join("key")).unwrap();
    assert!(read(&a, &vault).is_err());
    assert!(bind(&a, &who, "rotated", &vault).is_err());
    fs::remove_file(a.join("key")).unwrap();
    assert_eq!(read(&a, &vault).unwrap().unwrap().key, "first-key");

    // Local DB directories alongside joined markers must be rejected as mixed profiles.
    for rel in ["postgres", "hyperidle-pg", "runner-pg", "runner/runner-pg"] {
        let marker_path = a.join(rel);
        fs::create_dir_all(&marker_path).unwrap();
        assert!(read(&a, &vault).is_err(), "read accepted mixed {rel}");
        assert!(
            bind(&a, &who, "rotated", &vault).is_err(),
            "bind accepted mixed {rel}"
        );
        fs::remove_dir_all(a.join(rel.split('/').next().unwrap())).unwrap();
        assert_eq!(read(&a, &vault).unwrap().unwrap().key, "first-key");
    }
}

#[test]
fn rejects_unsafe_paths_and_leaves_no_artifacts_on_rejected_bind() {
    let dir = hyperidle_domain::temp::TempDir::new().unwrap();
    let vault = Memory::default();
    let a = dir.path().join("a");
    let who = member("https://one.example");
    bind(&a, &who, "first-key", &vault).unwrap();

    // read and joined_identity must reject symlinks, relative paths, root, and parent traversal.
    let link = dir.path().join("link");
    symlink(&a, &link).unwrap();
    assert!(read(&link, &vault).is_err());
    assert!(read(Path::new("relative"), &vault).is_err());
    assert!(read(Path::new("/"), &vault).is_err());
    assert!(read(&a.join("..").join("a"), &vault).is_err());
    assert!(read(&dir.path().join("missing"), &vault).unwrap().is_none());
    assert!(joined_identity(&a).unwrap().as_ref() == Some(&who));
    assert!(joined_identity(&link).is_err());
    assert!(joined_identity(Path::new("relative")).is_err());
    assert!(joined_identity(Path::new("/")).is_err());
    assert!(joined_identity(&a.join("..").join("a")).is_err());
    assert!(
        joined_identity(&dir.path().join("missing"))
            .unwrap()
            .is_none()
    );

    // bind on an existing private profile must not create host.lock.
    let private_dir = dir.path().join("private");
    fs::create_dir(&private_dir).unwrap();
    write_private(&private_dir.join("key"), b"local-key");
    assert!(bind(&private_dir, &who, "shared-key", &vault).is_err());
    assert!(!private_dir.join("host.lock").exists());
    assert_eq!(
        fs::read_to_string(private_dir.join("key")).unwrap(),
        "local-key"
    );

    // bind with invalid identity must not create the directory or host.lock.
    let bad_dir = dir.path().join("bad-identity");
    let untrimmed = Identity {
        address: " https://one.example".into(),
        team: "team".into(),
        person: "ada".into(),
    };
    assert!(bind(&bad_dir, &untrimmed, "shared-key", &vault).is_err());
    assert!(!bad_dir.exists());
    let empty_person = Identity {
        address: "https://one.example".into(),
        team: "team".into(),
        person: " ".into(),
    };
    assert!(bind(&bad_dir, &empty_person, "shared-key", &vault).is_err());
    assert!(!bad_dir.exists());
}

#[test]
fn rejects_corrupt_vault_key_and_malformed_metadata() {
    let dir = hyperidle_domain::temp::TempDir::new().unwrap();
    let vault = Memory::default();
    let a = dir.path().join("a");
    let who = member("https://one.example");
    bind(&a, &who, "first-key", &vault).unwrap();
    let id = fs::read_to_string(a.join("workspace-id")).unwrap();
    let profile: Value = serde_json::from_slice(&fs::read(a.join("joined.json")).unwrap()).unwrap();

    // Vault key containing whitespace must be rejected on read.
    vault
        .put(
            &id,
            json!({"profile": profile, "key": "bad key"})
                .to_string()
                .as_bytes(),
        )
        .unwrap();
    assert!(read(&a, &vault).is_err());

    // Extra field in joined.json (with matching vault) must be rejected.
    let extra = json!({
        "id": id,
        "address": who.address,
        "team": who.team,
        "person": who.person,
        "extra": true,
    });
    write_private(&a.join("joined.json"), extra.to_string().as_bytes());
    vault
        .put(
            &id,
            json!({"profile": extra, "key": "good-key"})
                .to_string()
                .as_bytes(),
        )
        .unwrap();
    assert!(read(&a, &vault).is_err());
    assert!(bind(&a, &who, "next-key", &vault).is_err());
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "writes a temporary Mac Keychain item"]
fn disposable_keychain() {
    let dir = hyperidle_domain::temp::TempDir::new().unwrap();
    let path = dir.path().join("shared");
    let who = member("https://demo.invalid");
    save(&path, &who, "temporary-one").unwrap();
    let id = fs::read_to_string(path.join("workspace-id")).unwrap();
    struct Cleanup(String);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = security_framework::passwords::delete_generic_password(SERVICE, &self.0);
        }
    }
    let cleanup = Cleanup(id);
    assert_eq!(load(&path).unwrap().unwrap().key, "temporary-one");
    save(&path, &who, "temporary-two").unwrap();
    assert_eq!(load(&path).unwrap().unwrap().key, "temporary-two");
    drop(cleanup);
    assert!(load(&path).is_err());
}

#[test]
fn sign_out_preserves_drafts_and_isolated_credentials() {
    let root = hyperidle_domain::temp::TempDir::new().unwrap();
    let vault = Memory::default();
    let a = root.path().join("a");
    let b = root.path().join("b");
    let who = member("https://one.example");
    bind(&a, &who, "key-a", &vault).unwrap();
    bind(&b, &who, "key-b", &vault).unwrap();
    let id = read(&a, &vault).unwrap().unwrap().id;
    fs::write(a.join("draft"), "hello").unwrap();
    let lock = File::open(a.join("host.lock")).unwrap();
    lock.lock().unwrap();
    assert!(revoke(&a, &id, &who, &vault, |_| panic!()).is_err());
    lock.unlock().unwrap();
    assert!(revoke(&a, "other", &who, &vault, |_| panic!()).is_err());
    assert!(
        revoke(
            &a,
            &id,
            &member("https://another.example"),
            &vault,
            |_| panic!()
        )
        .is_err()
    );
    assert!(revoke(&a, &id, &who, &vault, |_| false).is_err());
    assert_eq!(read(&a, &vault).unwrap().unwrap().key, "key-a");
    revoke(&a, &id, &who, &vault, |key| key == "key-a").unwrap();
    assert!(read(&a, &vault).is_err());
    assert!(a.join("signed-out").exists());
    assert_eq!(read(&b, &vault).unwrap().unwrap().key, "key-b");
    bind(&a, &who, "next", &vault).unwrap();
    assert!(!a.join("signed-out").exists());
    assert_eq!(read(&a, &vault).unwrap().unwrap().id, id);
    assert_eq!(fs::read_to_string(a.join("draft")).unwrap(), "hello");
}

#[test]
fn sign_out_retries_cleanly_after_vault_or_marker_failures_and_handles_missing_lock() {
    let root = hyperidle_domain::temp::TempDir::new().unwrap();
    let vault = Memory::default();
    let a = root.path().join("a");
    let who = member("https://one.example");
    bind(&a, &who, "key-a", &vault).unwrap();
    let id = read(&a, &vault).unwrap().unwrap().id;

    // 1. Failed vault removal must NOT leave `signed-out` behind and must allow retry.
    *vault.fail_remove.borrow_mut() = true;
    assert!(revoke(&a, &id, &who, &vault, |k| k == "key-a").is_err());
    assert!(
        !a.join("signed-out").exists(),
        "failed vault remove must not mark profile signed-out"
    );
    assert_eq!(read(&a, &vault).unwrap().unwrap().key, "key-a");
    *vault.fail_remove.borrow_mut() = false;

    // 2. Non-NotFound vault read error (e.g. locked Keychain) must fail without writing `signed-out`.
    *vault.fail_get.borrow_mut() = true;
    assert!(revoke(&a, &id, &who, &vault, |_| panic!()).is_err());
    assert!(!a.join("signed-out").exists());
    *vault.fail_get.borrow_mut() = false;

    // 3. Missing host.lock on a valid stopped joined profile must still allow sign-out,
    //    while wrong identity on a path without host.lock must not create host.lock.
    fs::remove_file(a.join("host.lock")).unwrap();
    assert!(
        revoke(
            &a,
            &id,
            &member("https://wrong.example"),
            &vault,
            |_| panic!()
        )
        .is_err()
    );
    assert!(!a.join("host.lock").exists());
    revoke(&a, &id, &who, &vault, |k| k == "key-a").unwrap();
    assert!(a.join("signed-out").exists());
    assert!(vault.items.borrow().get(&id).is_none());

    // 4. Retry after vault item was already removed (NotFound) completes writing `signed-out`.
    fs::remove_file(a.join("signed-out")).unwrap();
    revoke(&a, &id, &who, &vault, |_| panic!("no key left to confirm")).unwrap();
    assert!(a.join("signed-out").exists());

    // 5. Rejoin rejects a non-file (directory) at `signed-out` BEFORE mutating the vault.
    fs::remove_file(a.join("signed-out")).unwrap();
    bind(&a, &who, "active-key", &vault).unwrap();
    fs::create_dir(a.join("signed-out")).unwrap();
    assert!(bind(&a, &who, "replacement-key", &vault).is_err());
    fs::remove_dir(a.join("signed-out")).unwrap();
    assert_eq!(read(&a, &vault).unwrap().unwrap().key, "active-key");
}

#[test]
fn a_dropped_lock_is_free_even_with_a_copy_open() {
    let tmp = hyperidle_domain::temp::TempDir::new().unwrap();
    let path = tmp.path().join("host.lock");
    let file = std::fs::File::create(&path).unwrap();
    file.try_lock().unwrap();
    // A program another thread is starting has every open file until it runs.
    let _copy = file.try_clone().unwrap();
    drop(Lock(file));
    std::fs::File::open(&path).unwrap().try_lock().unwrap();
}
