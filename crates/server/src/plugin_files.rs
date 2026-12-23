use crate::{BundledPlugins, plugin_manifest};
use serde_json::Value;
use std::{
    fs, io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

#[derive(Clone)]
pub struct PluginStorage {
    pub base: PathBuf,
    pub shared: bool,
}

pub struct Snapshot {
    pub files: tempfile::TempDir,
    pub manifest: Value,
    pub address: String,
}

struct Scratch(tempfile::TempDir);

impl Scratch {
    fn new() -> io::Result<Self> {
        tempfile::Builder::new()
            .prefix("hi-plugin-scratch-")
            .tempdir()
            .map(Self)
    }

    fn path(&self) -> &Path {
        self.0.path()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        make_writable(self.0.path());
    }
}

#[cfg(unix)]
fn make_writable(dir: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let Ok(meta) = fs::symlink_metadata(dir) else {
        return;
    };
    if !meta.file_type().is_dir() {
        return;
    }
    let mode = meta.permissions().mode();
    if mode & 0o700 != 0o700 {
        let _ = fs::set_permissions(dir, fs::Permissions::from_mode(mode | 0o700));
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            make_writable(&entry.path());
        }
    }
}

#[cfg(not(unix))]
fn make_writable(_dir: &Path) {}

fn resolve_planned(path: &Path) -> io::Result<PathBuf> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    };
    let mut normalized = PathBuf::new();
    for component in absolute.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other),
        }
    }
    let mut tail = Vec::new();
    let mut cur = normalized.as_path();
    while !cur.exists() {
        let Some(name) = cur.file_name() else {
            break;
        };
        tail.push(name.to_os_string());
        let Some(parent) = cur.parent() else {
            break;
        };
        cur = parent;
    }
    let mut resolved = cur.canonicalize()?;
    for name in tail.into_iter().rev() {
        resolved.push(name);
    }
    Ok(resolved)
}

fn copy_tree(from: &Path, to: &Path) -> io::Result<()> {
    for child in fs::read_dir(from)? {
        let child = child?;
        if child.file_name() == ".git" {
            continue;
        }
        let dest = to.join(child.file_name());
        let kind = child.file_type()?;
        if kind.is_dir() {
            fs::create_dir(&dest)?;
            copy_tree(&child.path(), &dest)?;
        } else if kind.is_file() {
            fs::copy(child.path(), dest)?;
        } else {
            return Err(io::Error::other("Plugin contains a link or special file"));
        }
    }
    Ok(())
}

fn run(cmd: &mut Command) -> io::Result<()> {
    if cmd.stdin(Stdio::null()).output()?.status.success() {
        Ok(())
    } else {
        Err(io::Error::other("Cannot fetch plugin"))
    }
}

pub fn remove_snapshot(current: &Path, old: &str) {
    let old = Path::new(old);
    if fs::symlink_metadata(old).is_ok_and(|m| m.file_type().is_dir())
        && let Ok(real_old) = old.canonicalize()
        && real_old.parent() == current.parent()
        && real_old != current
        && real_old
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.starts_with("snapshot-"))
    {
        make_writable(&real_old);
        let _ = fs::remove_dir_all(&real_old);
    }
}

pub fn stage(
    storage: PluginStorage,
    source: Value,
    bundles: Option<BundledPlugins>,
) -> Result<Snapshot, String> {
    let kind = source["kind"].as_str().unwrap_or_default();
    let address = match kind {
        "bundled" => source["name"].as_str(),
        "folder" | "zip" => source["path"].as_str(),
        "git" => source["url"].as_str(),
        _ => return Err("Unknown plugin source".into()),
    }
    .ok_or("Missing address")?;
    if storage.shared && kind != "bundled" {
        return Err("On a shared server only bundled plugins can be installed.".into());
    }
    let planned_base = resolve_planned(&storage.base).map_err(|e| e.to_string())?;
    if let Some(ref root) = bundles
        && let Ok(real_bundles) = root.0.canonicalize()
        && planned_base == real_bundles
    {
        return Err("Bundled plugins directory cannot be the plugin storage directory".into());
    }
    let (source_dir, scratch) = match kind {
        "bundled" => {
            let dir = bundles
                .and_then(|root| {
                    fs::read_dir(root.0)
                        .ok()?
                        .flatten()
                        .find(|entry| {
                            entry.file_type().is_ok_and(|t| t.is_dir())
                                && plugin_manifest::parse(&entry.path())
                                    .is_ok_and(|m| m["name"] == address)
                        })
                        .map(|e| e.path())
                })
                .ok_or_else(|| format!("No bundled plugin named \"{address}\"."))?;
            (dir, None)
        }
        "git" => {
            let scratch = Scratch::new().map_err(|e| e.to_string())?;
            let repo = scratch.path().join("repo");
            run(Command::new("git")
                .env("GIT_TERMINAL_PROMPT", "0")
                .env_remove("GIT_DIR")
                .env_remove("GIT_WORK_TREE")
                .args(["clone", "--depth", "1", "--", address])
                .arg(&repo))
            .map_err(|_| "Failed to clone git repository")?;
            (repo, Some(scratch))
        }
        "zip" => {
            let zip = fs::canonicalize(address).map_err(|_| "Zip file not found")?;
            if !zip.is_file() {
                return Err("Zip file not found".into());
            }
            let scratch = Scratch::new().map_err(|e| e.to_string())?;
            let archive = scratch.path().join("archive.zip");
            #[cfg(unix)]
            std::os::unix::fs::symlink(&zip, &archive).map_err(|e| e.to_string())?;
            #[cfg(not(unix))]
            fs::copy(&zip, &archive).map_err(|e| e.to_string())?;
            let extracted = scratch.path().join("extracted");
            fs::create_dir(&extracted).map_err(|e| e.to_string())?;
            run(Command::new("unzip").current_dir(scratch.path()).args([
                "-P",
                "",
                "-o",
                "archive.zip",
                "-d",
                "extracted",
            ]))
            .map_err(|_| "Failed to extract zip")?;
            (extracted, Some(scratch))
        }
        "folder" => (PathBuf::from(address), None),
        _ => return Err("Unknown plugin source".into()),
    };
    let real_source = source_dir.canonicalize().map_err(|e| e.to_string())?;
    if planned_base.starts_with(&real_source) {
        return Err("Source contains the plugin storage directory".into());
    }
    if !real_source.join("plugin.json").is_file() {
        return Err("No plugin.json found at plugin root".into());
    }
    fs::create_dir_all(&storage.base).map_err(|e| e.to_string())?;
    let base = storage.base.canonicalize().map_err(|e| e.to_string())?;
    let files = tempfile::Builder::new()
        .prefix("snapshot-")
        .tempdir_in(base)
        .map_err(|e| e.to_string())?;
    if files.path().starts_with(&real_source) {
        return Err("Source contains the plugin storage directory".into());
    }
    copy_tree(&real_source, files.path()).map_err(|e| e.to_string())?;
    drop(scratch);
    let manifest = plugin_manifest::parse(files.path())?;
    Ok(Snapshot {
        files,
        manifest,
        address: address.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn local_sources_are_independent_and_discarded_on_failure() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("Local plugin");
        let base = dir.path().join("Install base");
        fs::create_dir(&src).unwrap();
        let plugin = src.join("plugin.json");
        fs::write(&plugin,r#"{"$schema":"https://agent-plugins.org/schemas/1.0.0/plugin.schema.json","name":"sample"}"#).unwrap();
        let storage = PluginStorage {
            base: base.clone(),
            shared: false,
        };
        let source = json!({"kind":"folder","path":src});
        let a = stage(storage.clone(), source.clone(), None).unwrap();
        fs::write(&plugin, "{}").unwrap();
        assert!(stage(storage.clone(), source.clone(), None).is_err());
        assert_eq!(fs::read_dir(&base).unwrap().count(), 1);
        assert_eq!(
            plugin_manifest::parse(a.files.path()).unwrap()["name"],
            "sample"
        );
        fs::copy(a.files.path().join("plugin.json"), &plugin).unwrap();
        let archive = dir.path().join("test.zip");
        run(Command::new("zip")
            .current_dir(&src)
            .arg(&archive)
            .arg("plugin.json"))
        .unwrap();
        let b = stage(storage.clone(), json!({"kind":"zip","path":archive}), None).unwrap();
        assert_eq!(a.manifest, b.manifest);
        run(Command::new("git").current_dir(&src).args(["init", "-q"])).unwrap();
        run(Command::new("git")
            .current_dir(&src)
            .args(["add", "plugin.json"]))
        .unwrap();
        run(Command::new("git").current_dir(&src).args([
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "user.name=test",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-m",
            "sample",
        ]))
        .unwrap();
        let c = stage(storage.clone(), json!({"kind":"git","url":src}), None).unwrap();
        assert_eq!(a.manifest, c.manifest);
        assert!(!c.files.path().join(".git").exists());
        assert!(
            stage(
                storage,
                json!({"kind":"bundled","name":"../Local plugin"}),
                Some(BundledPlugins(dir.path().into()))
            )
            .is_err()
        );
    }

    #[test]
    fn shared_storage_and_overlap_refuse_before_io() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        fs::create_dir(&src).unwrap();
        fs::write(
            src.join("plugin.json"),
            r#"{"$schema":"https://agent-plugins.org/schemas/1.0.0/plugin.schema.json","name":"sample"}"#,
        )
        .unwrap();

        // shared: true must refuse folder/zip/git in stage() itself before creating storage.base.
        let shared_base = dir.path().join("never-created");
        let shared_storage = PluginStorage {
            base: shared_base.clone(),
            shared: true,
        };
        assert!(stage(shared_storage, json!({"kind":"folder","path":src}), None).is_err());
        assert!(
            !shared_base.exists(),
            "shared refusal in stage() must happen before creating storage.base"
        );

        // storage.base equal to bundles directory must be refused without creating snapshots inside bundles.
        let bundles_dir = dir.path().join("bundles");
        let bundled_plugin = bundles_dir.join("sample");
        fs::create_dir_all(&bundled_plugin).unwrap();
        fs::copy(src.join("plugin.json"), bundled_plugin.join("plugin.json")).unwrap();
        assert!(
            stage(
                PluginStorage {
                    base: bundles_dir.clone(),
                    shared: false,
                },
                json!({"kind":"bundled","name":"sample"}),
                Some(BundledPlugins(bundles_dir.clone()))
            )
            .is_err(),
            "storage.base == bundles must be refused"
        );
        assert_eq!(fs::read_dir(&bundles_dir).unwrap().count(), 1);

        // Uncreated storage.base inside source must be refused without creating a folder inside source.
        let nested_base = src.join("nested-storage");
        assert!(
            stage(
                PluginStorage {
                    base: nested_base.clone(),
                    shared: false,
                },
                json!({"kind":"folder","path":src}),
                None
            )
            .is_err()
        );
        assert!(
            !nested_base.exists(),
            "overlap check must happen before creating storage.base inside source"
        );
    }

    #[test]
    fn remove_snapshot_handles_readonly_and_guards_unrelated() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("base");
        fs::create_dir(&base).unwrap();
        let real_base = base.canonicalize().unwrap();
        let current = real_base.join("snapshot-current");
        let old = real_base.join("snapshot-old");
        let old_sub = old.join("locked");
        fs::create_dir(&current).unwrap();
        fs::create_dir_all(&old_sub).unwrap();
        fs::write(old_sub.join("file.txt"), "x").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&old_sub, fs::Permissions::from_mode(0o555)).unwrap();
        }
        remove_snapshot(&current, old.to_str().unwrap());
        assert!(
            !old.exists(),
            "old snapshot with read-only subdir must be removed"
        );
        assert!(current.is_dir());

        // Self, non-snapshot child, and outside snapshot-* must all survive.
        let keep_in_base = real_base.join("manual-dir");
        let outside = dir.path().join("snapshot-outside");
        fs::create_dir(&keep_in_base).unwrap();
        fs::create_dir(&outside).unwrap();
        remove_snapshot(&current, current.to_str().unwrap());
        remove_snapshot(&current, keep_in_base.to_str().unwrap());
        remove_snapshot(&current, outside.to_str().unwrap());
        assert!(current.is_dir());
        assert!(keep_in_base.is_dir());
        assert!(outside.is_dir());
    }
}
