use std::{
    fs,
    io::Write,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

pub fn remember_name(profile: &Path, company: &str) {
    if let Ok(mut f) = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(profile.join("workspace-name"))
    {
        let _ = f.write_all(company.trim().as_bytes());
    }
}

fn label(profile: &Path) -> Option<String> {
    let regular = |name: &str, limit: u64| {
        profile
            .join(name)
            .symlink_metadata()
            .is_ok_and(|m| m.is_file() && m.len() <= limit)
    };
    if !regular("workspace-id", 64) {
        return None;
    }
    crate::local::marker(profile)?;
    let folder = profile.file_name()?.to_str()?;
    if let Some(address) = hyperidle_profile::joined_address(profile).ok()? {
        if hyperidle_connect::address(&address).ok()? != address {
            return None;
        }
        return Some(format!("{address} · {folder}"));
    }
    if !regular("key", 65536) {
        return None;
    }
    let name = regular("workspace-name", 1024)
        .then(|| fs::read_to_string(profile.join("workspace-name")).ok())
        .flatten()
        .filter(|s| !s.trim().is_empty() && !s.chars().any(char::is_control));
    Some(match name {
        Some(company) => format!("{company} · {folder}"),
        None => format!("{folder} · On this Mac"),
    })
}

pub fn discover(root: &Path) -> Vec<(String, PathBuf)> {
    if !root.is_absolute() || !root.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        return vec![];
    }
    // The initial native release stored its local profile at the support root.
    let mut rows: Vec<_> = std::iter::once(root.to_owned())
        .chain(
            fs::read_dir(root)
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
        let dir = tempfile::tempdir().unwrap();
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
        remember_name(&local, " Studio ");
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
}
