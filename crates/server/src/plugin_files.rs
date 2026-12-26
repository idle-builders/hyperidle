use crate::{BundledPlugins, plugin_manifest};
use serde_json::Value;
use std::{
    fs, io,
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
};

/// Where installs keep their files. Without a folder an install still stands,
/// it just has no MCP servers and nothing to restore from.
#[derive(Clone, Default)]
pub struct PluginStorage {
    pub base: Option<PathBuf>,
    pub shared: bool,
}

/// A fetched plugin: what it declares, and a copy of its files ready to move
/// into the install's own folder.
pub struct Fetched {
    pub manifest: Value,
    pub address: String,
    source: PathBuf,
    base: Option<PathBuf>,
    copy: Option<tempfile::TempDir>,
}

struct Scratch(tempfile::TempDir);

impl Scratch {
    fn new() -> io::Result<Self> {
        tempfile::Builder::new()
            .prefix("hi-plugin-")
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

/// The path with the links of its existing part followed.
fn resolve_planned(path: &Path) -> PathBuf {
    let mut cur = plugin_manifest::resolve(path);
    let mut tail = Vec::new();
    loop {
        if let Ok(mut real) = cur.canonicalize() {
            real.extend(tail.into_iter().rev());
            return real;
        }
        let Some(name) = cur.file_name() else {
            return cur;
        };
        tail.push(name.to_os_string());
        cur.pop();
    }
}

/// Copies files and folders. A link is copied as a link to what it named where it
/// was, never followed: reading one that leaves the install folder is refused.
fn copy_tree(from: &Path, to: &Path) -> io::Result<()> {
    fs::create_dir(to)?;
    for child in fs::read_dir(from)? {
        let child = child?;
        let dest = to.join(child.file_name());
        let kind = child.file_type()?;
        if kind.is_dir() {
            copy_tree(&child.path(), &dest)?;
        } else if kind.is_file() {
            fs::copy(child.path(), dest)?;
        } else if kind.is_symlink() {
            let target = plugin_manifest::resolve(&from.join(fs::read_link(child.path())?));
            std::os::unix::fs::symlink(target, dest)?;
        } else {
            return Err(io::Error::other("Cannot copy a special file"));
        }
    }
    Ok(())
}

fn run(program: &str, command: &mut Command, args: &[&str]) -> Result<(), String> {
    let output = command.stdin(Stdio::null()).output().map_err(|error| {
        if error.kind() == io::ErrorKind::NotFound {
            format!("spawnSync {program} ENOENT")
        } else {
            error.to_string()
        }
    })?;
    if output.status.success() {
        return Ok(());
    }
    let mut message = format!("Command failed: {program} {}", args.join(" "));
    if !output.stderr.is_empty() {
        message.push('\n');
        message.push_str(&String::from_utf8_lossy(&output.stderr));
    }
    Err(message)
}

/// A copy of `source` inside `base`, if it can be made.
fn copy_into(base: &Path, source: &Path) -> Option<tempfile::TempDir> {
    // A source that is itself a link, or holds the storage folder, is not copied.
    if fs::symlink_metadata(source).ok()?.is_symlink()
        || resolve_planned(base).starts_with(resolve_planned(source))
    {
        return None;
    }
    fs::create_dir_all(base).ok()?;
    let copy = tempfile::Builder::new()
        .prefix("staging-")
        .tempdir_in(base)
        .ok()?;
    copy_tree(source, &copy.path().join("plugin")).ok()?;
    Some(copy)
}

impl Fetched {
    /// Replaces the install's folder with the fetched files and answers with it.
    /// A source that already is that folder stays as it is.
    pub fn persist(&self, id: &str) -> Option<String> {
        let mut parts = Path::new(id).components();
        if !matches!(
            (parts.next(), parts.next()),
            (Some(Component::Normal(_)), None)
        ) {
            return None;
        }
        let dest = self.base.as_ref()?.join(id);
        if plugin_manifest::resolve(&dest) != self.source {
            let copy = self.copy.as_ref()?;
            match fs::symlink_metadata(&dest) {
                Ok(meta) if meta.file_type().is_dir() => {
                    make_writable(&dest);
                    fs::remove_dir_all(&dest).ok()?;
                }
                Ok(_) => fs::remove_file(&dest).ok()?,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(_) => return None,
            }
            fs::rename(copy.path().join("plugin"), &dest).ok()?;
        }
        dest.to_str().map(str::to_owned)
    }
}

pub fn stage(
    storage: PluginStorage,
    source: Value,
    bundles: Option<BundledPlugins>,
) -> Result<Fetched, String> {
    let kind = source["kind"].as_str().unwrap_or_default();
    let address = match kind {
        "bundled" => source["name"].as_str(),
        "folder" | "zip" => source["path"].as_str(),
        "git" => source["url"].as_str(),
        _ => return Err("Unknown plugin source".into()),
    }
    .ok_or("Missing address")?;
    if let (Some(base), Some(root)) = (&storage.base, &bundles)
        && resolve_planned(base) == resolve_planned(&root.0)
    {
        return Err("Bundled plugins directory cannot be the plugin storage directory".into());
    }
    let scratch = match kind {
        "git" | "zip" => Some(Scratch::new().map_err(|e| e.to_string())?),
        _ => None,
    };
    let has_manifest = |dir: &Path| dir.join("plugin.json").exists();
    let dir = match (kind, &scratch) {
        ("git", Some(scratch)) => {
            let repo = scratch.path().join("repo");
            let target = repo.to_string_lossy();
            run(
                "git",
                Command::new("git")
                    .env("GIT_TERMINAL_PROMPT", "0")
                    .env_remove("GIT_DIR")
                    .env_remove("GIT_WORK_TREE")
                    .args(["clone", "--depth", "1", "--", address])
                    .arg(&repo),
                &["clone", "--depth", "1", address, &target],
            )
            .map_err(|e| format!("Failed to clone git repository {address}: {e}"))?;
            if !has_manifest(&repo) {
                return Err(format!(
                    "No plugin.json found at the root of the cloned repository: {address}"
                ));
            }
            repo
        }
        ("zip", Some(scratch)) => {
            let zip = plugin_manifest::resolve(Path::new(address));
            let shown = zip.display();
            if !zip.exists() {
                return Err(format!("Zip file not found: {shown}"));
            }
            let extracted = scratch.path().join("extracted");
            let (archive, target) = (zip.to_string_lossy(), extracted.to_string_lossy());
            let args = [&*archive, "-d", &*target];
            // An empty password keeps an encrypted zip from waiting at a prompt.
            run(
                "unzip",
                Command::new("unzip").args(["-P", ""]).args(args),
                &args,
            )
            .map_err(|e| format!("Failed to extract zip {shown}: {e}. Is 'unzip' installed?"))?;
            if !has_manifest(&extracted) {
                return Err("No plugin.json found at the root of the zip. The zip must contain plugin.json at its top level, not inside a subdirectory.".into());
            }
            extracted
        }
        _ => {
            let dir = if kind == "bundled" {
                bundles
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
                    .ok_or_else(|| format!("No bundled plugin named \"{address}\"."))?
            } else {
                PathBuf::from(address)
            };
            let dir = plugin_manifest::resolve(&dir);
            if !has_manifest(&dir) {
                return Err(format!("No plugin.json found in folder: {}", dir.display()));
            }
            dir
        }
    };
    let manifest = plugin_manifest::parse(&dir)?;
    let copy = storage
        .base
        .as_deref()
        .and_then(|base| copy_into(base, &dir));
    Ok(Fetched {
        manifest,
        address: address.to_owned(),
        source: dir,
        base: storage.base,
        copy,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const MANIFEST: &str = r#"{"$schema":"https://agent-plugins.org/schemas/1.0.0/plugin.schema.json","name":"sample"}"#;

    fn storage(base: &Path) -> PluginStorage {
        PluginStorage {
            base: Some(base.into()),
            shared: false,
        }
    }

    #[test]
    fn a_fetched_plugin_replaces_the_install_folder_only_when_persisted() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("Local plugin");
        let base = dir.path().join("Install base");
        fs::create_dir(&src).unwrap();
        fs::write(src.join("plugin.json"), MANIFEST).unwrap();
        fs::write(dir.path().join("secret"), "secret").unwrap();
        std::os::unix::fs::symlink("../secret", src.join("out")).unwrap();
        fs::create_dir_all(base.join("sample@t/old")).unwrap();

        let fetched = stage(storage(&base), json!({"kind":"folder","path":src}), None).unwrap();
        assert!(base.join("sample@t/old").is_dir());
        let installed = fetched.persist("sample@t").unwrap();
        drop(fetched);
        assert_eq!(Path::new(&installed), base.join("sample@t"));
        assert!(!base.join("sample@t/old").exists());
        assert_eq!(fs::read_dir(&base).unwrap().count(), 1);
        let link = base.join("sample@t/out");
        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(fs::read_link(&link).unwrap(), dir.path().join("secret"));

        let again = stage(
            storage(&base),
            json!({"kind":"folder","path":installed}),
            None,
        )
        .unwrap();
        assert_eq!(again.persist("sample@t"), Some(installed.clone()));
        assert!(Path::new(&installed).join("plugin.json").is_file());
    }

    #[test]
    fn a_plugin_holding_the_storage_folder_installs_without_files() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        fs::create_dir(&src).unwrap();
        fs::write(src.join("plugin.json"), MANIFEST).unwrap();
        let base = src.join("nested-storage");
        let fetched = stage(storage(&base), json!({"kind":"folder","path":src}), None).unwrap();
        assert_eq!(fetched.persist("sample@t"), None);
        assert!(!base.exists());

        let bundles = dir.path().join("bundles");
        fs::create_dir_all(bundles.join("sample")).unwrap();
        fs::write(bundles.join("sample/plugin.json"), MANIFEST).unwrap();
        assert!(
            stage(
                storage(&bundles),
                json!({"kind":"bundled","name":"sample"}),
                Some(BundledPlugins(bundles.clone()))
            )
            .is_err()
        );
        assert_eq!(fs::read_dir(&bundles).unwrap().count(), 1);

        let safe = dir.path().join("safe-base");
        let precious = dir.path().join("precious");
        fs::create_dir_all(safe.join("sample@a")).unwrap();
        fs::create_dir(&precious).unwrap();
        fs::write(precious.join("keep"), "stay").unwrap();
        let fetched = stage(storage(&safe), json!({"kind":"folder","path":src}), None).unwrap();
        assert_eq!(fetched.persist("sample@a/../../precious"), None);
        assert_eq!(fetched.persist("../precious"), None);
        assert!(precious.join("keep").is_file());
    }
}
