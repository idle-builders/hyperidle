use std::{
    fs,
    io::Write,
    os::unix::fs::OpenOptionsExt,
    path::{Component, Path, PathBuf},
};

pub(crate) fn root_path(raw: &Path) -> Option<PathBuf> {
    if !raw.is_absolute() || raw.components().any(|c| c == Component::ParentDir) {
        return None;
    }
    let normalized: PathBuf = raw.components().collect();
    (normalized != Path::new("/")).then_some(normalized)
}

/// The mark of a local workspace made for the first-start page, until somebody is in it. It
/// lies beside the folder, which the host wants empty before it starts.
fn unstarted_mark(profile: &Path) -> PathBuf {
    let mut name = profile.file_name().unwrap_or_default().to_owned();
    name.push(".unstarted");
    profile.with_file_name(name)
}

pub fn mark_unstarted(profile: &Path) -> std::io::Result<()> {
    fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(unstarted_mark(profile))
        .map(drop)
}

pub fn unstarted(profile: &Path) -> bool {
    unstarted_mark(profile)
        .symlink_metadata()
        .is_ok_and(|m| m.is_file())
        && !profile.join("workspace-name").is_file()
        && !profile.join(hyperidle_profile::JOINED).is_file()
}

pub fn started(profile: &Path) -> std::io::Result<bool> {
    match fs::remove_file(unstarted_mark(profile)) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

pub fn remember_name(profile: &Path, company: &str) {
    let trimmed = company.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return;
    }
    if let Ok(mut f) = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(profile.join("workspace-name"))
    {
        let _ = f.write_all(trimmed.as_bytes());
    }
}

fn label(profile: &Path) -> Option<String> {
    let regular = |name: &str, limit: u64| {
        profile
            .join(name)
            .symlink_metadata()
            .is_ok_and(|m| m.is_file() && m.len() <= limit)
    };
    if !regular(hyperidle_profile::WORKSPACE_ID, 64) {
        return None;
    }
    crate::local::marker(profile)?;
    let folder = profile.file_name()?.to_str()?;
    if let Some(identity) = hyperidle_profile::joined_identity(profile).ok()? {
        let address = identity.address;
        if hyperidle_connect::address(&address).ok()? != address {
            return None;
        }
        return Some(format!("{address} · {folder}"));
    }
    if !profile
        .join(hyperidle_profile::KEY)
        .symlink_metadata()
        .is_ok_and(|m| m.is_file() && m.len() > 0 && m.len() <= 65536)
    {
        return None;
    }
    let name = regular("workspace-name", 1024)
        .then(|| fs::read_to_string(profile.join("workspace-name")).ok())
        .flatten()
        .filter(|s| !s.trim().is_empty() && !s.chars().any(char::is_control))
        .map(|s| s.trim().to_owned());
    Some(match name {
        Some(company) => format!("{company} · {folder}"),
        None => format!("{folder} · On this Mac"),
    })
}

pub fn discover(root: &Path) -> Vec<(String, PathBuf)> {
    let Some(root) = root_path(root) else {
        return vec![];
    };
    if !root.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        return vec![];
    }
    // The initial native release stored its local profile at the support root.
    let mut rows: Vec<_> = std::iter::once(root.clone())
        .chain(
            fs::read_dir(&root)
                .into_iter()
                .flatten()
                .flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                .map(|e| e.path()),
        )
        .filter_map(|path| Some((label(&path)?, path)))
        .collect();
    rows.sort();
    rows
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};
    #[test]
    fn discovers_only_workspace_profiles_without_starting_services() {
        let dir = hyperidle_domain::temp::TempDir::new().unwrap();
        let root = dir.path().join("HyperIdle Native");
        assert!(discover(&root).is_empty());
        assert!(!root.exists());
        let id = "550e8400-e29b-41d4-a716-446655440000";
        let local = root.join("Local");
        let shared = root.join("Shared");
        for p in [
            &root,
            &local,
            &shared,
            &root.join("Partial"),
            &root.join("Project/Local"),
            &dir.path().join("HyperIdle Development"),
        ] {
            fs::create_dir_all(p).unwrap();
            fs::write(p.join("workspace-id"), id).unwrap();
        }
        fs::write(root.join("key"), "private").unwrap();
        fs::write(local.join("key"), "private").unwrap();
        mark_unstarted(&local).unwrap();
        assert!(unstarted(&local));
        remember_name(&local, " Studio ");
        assert!(
            !unstarted(&local),
            "a stale mark cannot hide a named workspace"
        );
        fs::write(root.join("Project/Local/key"), "private").unwrap();
        fs::write(
            shared.join("joined.json"),
            format!(
                r#"{{"id":"{id}","address":"https://team.example.org","person":"a","team":"b"}}"#
            ),
        )
        .unwrap();
        symlink(&local, root.join("Link")).unwrap();
        for path in [shared.join("workspace-id"), shared.join("joined.json")] {
            fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
        }
        let rows = discover(&root);
        assert_eq!(rows.len(), 3, "{rows:?}");
        assert!(
            rows.iter()
                .any(|(n, p)| p == &local && n.contains("Studio"))
        );
        assert!(
            rows.iter()
                .any(|(n, p)| p == &shared && n.contains("team.example.org"))
        );
        assert!(rows.iter().any(|(_, p)| p == &root));
        assert!(!local.join("host.lock").exists());
        fs::write(shared.join("key"), "wrong").unwrap();
        fs::write(local.join("workspace-id"), "broken").unwrap();
        assert_eq!(discover(&root).len(), 1);
    }

    #[test]
    fn rejects_unsafe_roots_empty_keys_and_control_workspace_names() {
        let dir = hyperidle_domain::temp::TempDir::new().unwrap();
        let root = dir.path().join("support");
        let empty_key = root.join("EmptyKey");
        let named = root.join("Local");
        let id = "550e8400-e29b-41d4-a716-446655440000";
        for p in [&empty_key, &named] {
            fs::create_dir_all(p).unwrap();
            fs::write(p.join("workspace-id"), id).unwrap();
        }
        fs::write(empty_key.join("key"), "").unwrap();
        fs::write(named.join("key"), "secret").unwrap();
        remember_name(&named, "bad\nname");
        assert!(!named.join("workspace-name").exists());
        fs::write(named.join("workspace-name"), "  Studio  ").unwrap();

        let rows = discover(&root);
        assert_eq!(rows, vec![("Studio · Local".into(), named.clone())]);

        let link = dir.path().join("link");
        symlink(&root, &link).unwrap();
        assert!(discover(&link).is_empty());
        assert!(discover(Path::new("/")).is_empty());
        assert!(discover(&root.join("..").join("support")).is_empty());
        assert!(root_path(Path::new("/")).is_none());
        assert!(root_path(&root.join("..").join("support")).is_none());
        assert_eq!(root_path(&root.join(".")), Some(root));
    }
}
