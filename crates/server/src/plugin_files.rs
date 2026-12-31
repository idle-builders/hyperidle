use crate::BundledPlugins;
use hyperidle_domain::{plugin_manifest, temp::TempDir};
use hyperidle_http::percent_decode;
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
    /// Where it came from, without a password.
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

/// `said` without the name and password in `address`, as written there and as git decodes them.
/// The user in `ssh://git@host` is part of the address, not a secret.
fn without_password(address: &str, said: &str) -> String {
    let host = address
        .split_once("://")
        .and_then(|(_, rest)| rest.split('/').next());
    let Some((who, _)) = host.and_then(|host| host.rsplit_once('@')) else {
        return said.to_owned();
    };
    let said = if who.contains(':') || !address.starts_with("ssh://") {
        said.replace(&format!("://{who}@"), "://")
    } else {
        said.to_owned()
    };
    // Git may leave out the scheme.
    if who.contains(':') {
        let plain = String::from_utf8_lossy(&percent_decode(who)).into_owned();
        said.replace(&format!("{who}@"), "")
            .replace(&format!("{plain}@"), "")
    } else {
        said
    }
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
            .map_err(|e| {
                without_password(
                    address,
                    &format!("Failed to clone git repository {address}: {e}"),
                )
            })?;
            if !has_manifest(&repo) {
                return Err(without_password(
                    address,
                    &format!(
                        "No plugin.json found at the root of the cloned repository: {address}"
                    ),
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
        address: match kind {
            "git" => without_password(address, address),
            _ => address.to_owned(),
        },
        stored,
        mcp,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn git(address: &str) -> Result<Fetched, String> {
        stage(json!({"kind": "git", "url": address}), None)
    }

    #[test]
    fn a_failed_clone_does_not_repeat_the_password() {
        for scheme in ["http", "git"] {
            let said = git(&format!("{scheme}://name:s3cr3t@127.0.0.1:1/plugin.git"))
                .err()
                .unwrap();
            assert!(
                said.contains(&format!("{scheme}://127.0.0.1:1/plugin.git")),
                "{said}"
            );
            assert!(
                !said.contains("s3cr3t") && !said.contains("name:"),
                "{said}"
            );
        }
        for (address, shown) in [
            ("https://a:b c\"'),;%40@d@host/p.git", "https://host/p.git"),
            ("https://t0ken@host:8443/p.git", "https://host:8443/p.git"),
            ("https://host/p@v2.git", "https://host/p@v2.git"),
            ("https://git@host/git@v2.git", "https://host/git@v2.git"),
            ("https://a:b#c?d@host/p.git", "https://host/p.git"),
            ("ssh://git@host:22/p.git", "ssh://git@host:22/p.git"),
            ("git@host:p.git", "git@host:p.git"),
        ] {
            assert_eq!(without_password(address, address), shown);
        }
        // What git says of a git:// address without a port.
        for said in ["a:b%21c@host", "a:b!c@host"] {
            assert_eq!(
                without_password(
                    "git://a:b%21c@host/p.git",
                    &format!("unable to look up {said}")
                ),
                "unable to look up host"
            );
        }
    }

    /// Runs itself again with a git that finds the address in a local folder.
    #[test]
    fn a_cloned_plugin_keeps_its_address_without_the_password() {
        const ADDRESS: &str = "https://name:s3cr3t@plugins.invalid/plugin.git";
        const CHILD: &str = "HYPERIDLE_TEST_PLUGIN_CLONE";
        if std::env::var_os(CHILD).is_some() {
            let fetched = git(ADDRESS).unwrap();
            assert_eq!(fetched.manifest["name"], "habits");
            assert_eq!(fetched.address, "https://plugins.invalid/plugin.git");
            return;
        }
        let dir = TempDir::new().unwrap();
        fs::write(
            dir.path().join("plugin.json"),
            r#"{"$schema":"https://agent-plugins.org/schemas/1.0.0/plugin.schema.json","name":"habits","version":"1.0.0"}"#,
        )
        .unwrap();
        let who = ["-c", "user.name=t", "-c", "user.email=t@example.invalid"];
        for args in [
            &["init", "-q"][..],
            &["add", "."],
            &["-c", "commit.gpgsign=false", "commit", "-qm", "plugin"],
        ] {
            let mut command = Command::new("git");
            command.current_dir(dir.path()).args(who).args(args);
            assert!(command.status().unwrap().success());
        }
        let child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "plugin_files::tests::a_cloned_plugin_keeps_its_address_without_the_password",
            ])
            .env(CHILD, "1")
            .env("GIT_CONFIG_COUNT", "1")
            .env(
                "GIT_CONFIG_KEY_0",
                format!("url.file://{}.insteadOf", dir.path().display()),
            )
            .env("GIT_CONFIG_VALUE_0", ADDRESS)
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&child.stdout);
        assert!(
            child.status.success() && said.contains("1 passed"),
            "{said}"
        );
    }
}
