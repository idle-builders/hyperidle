use crate::BundledPlugins;
use hyperidle_domain::{plugin_manifest, temp::TempDir};
use serde_json::Value;
use std::{
    fs, io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

/// The most an install may keep of a plugin.
const MOST: usize = 32 << 20;

/// A fetched plugin: everything an install keeps of its files.
pub struct Fetched {
    pub manifest: Value,
    pub address: String,
    /// `manifest` as it is stored.
    pub stored: String,
    /// The names of its MCP servers, as they are stored.
    pub mcp: String,
}

struct Scratch(TempDir);

impl Scratch {
    fn new() -> io::Result<Self> {
        TempDir::with_prefix(std::env::temp_dir(), "hi-plugin-").map(Self)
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

pub fn stage(source: Value, bundles: Option<BundledPlugins>) -> Result<Fetched, String> {
    let kind = source["kind"].as_str().unwrap_or_default();
    let address = match kind {
        "bundled" => source["name"].as_str(),
        "folder" | "zip" => source["path"].as_str(),
        "git" => source["url"].as_str(),
        _ => return Err("Unknown plugin source".into()),
    }
    .ok_or("Missing address")?;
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
    let stored = manifest.to_string();
    let mcp = plugin_manifest::mcp_names(&dir);
    let size = stored.len() + mcp.len();
    if size > MOST {
        return Err(format!(
            "Plugin is too large: its agents, workflows, skills and MCP server names take {size} bytes, and at most {MOST} are kept."
        ));
    }
    Ok(Fetched {
        manifest,
        address: address.to_owned(),
        stored,
        mcp,
    })
}
