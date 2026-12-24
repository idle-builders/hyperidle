//! Inspect an offline Electron userData copy. Never open databases or credential files.
use serde_json::{Value, json};
use std::{
    fs,
    io::{ErrorKind, Read},
    os::unix::fs::OpenOptionsExt,
    path::{Component, Path},
};

fn kind(path: &Path) -> &'static str {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_file() => "file",
        Ok(m) if m.is_dir() => "directory",
        Err(e) if e.kind() == ErrorKind::NotFound => "absent",
        _ => "unsafe",
    }
}

fn store(dir: &Path) -> &'static str {
    match kind(dir) {
        "directory" => {}
        "absent" => return "absent",
        _ => return "unsafe",
    }
    let global = dir.join("global");
    match kind(&global) {
        "directory" => {}
        "absent" => return "incomplete",
        _ => return "unsafe",
    }
    // Both files exist and hold data in every finished cluster; an interrupted copy can lack either.
    for path in [dir.join("PG_VERSION"), global.join("pg_control")] {
        match fs::symlink_metadata(&path) {
            Ok(m) if m.is_file() && m.len() > 0 => {}
            Ok(m) if m.is_file() => return "incomplete",
            Err(e) if e.kind() == ErrorKind::NotFound => return "incomplete",
            _ => return "unsafe",
        }
    }
    "marked"
}

/// Electron discards the whole file when one field has the wrong type, then boots locally.
fn valid(v: &Value) -> bool {
    let window = v.get("windowState").is_none_or(|w| {
        w.is_object()
            && ["x", "y", "width", "height"]
                .iter()
                .all(|k| w.get(k).is_none_or(Value::is_number))
            && ["isMaximized", "isFullScreen"]
                .iter()
                .all(|k| w.get(k).is_none_or(Value::is_boolean))
    });
    let server = match &v["serverUrl"] {
        Value::Null => true,
        Value::String(s) => s
            .strip_prefix("https://")
            .or_else(|| s.strip_prefix("http://"))
            .is_some_and(|host| !host.is_empty() && !host.contains(char::is_whitespace)),
        _ => false,
    };
    let mode = match &v["backendMode"] {
        Value::Null => true,
        Value::String(s) => s == "local" || s == "shared",
        _ => false,
    };
    window && server && mode && v.get("loginItemSet").is_none_or(Value::is_boolean)
}

fn plugin_count(dir: &Path) -> Option<usize> {
    let mut count = 0;
    for entry in fs::read_dir(dir).ok()? {
        let entry = entry.ok()?;
        if entry.file_type().ok()?.is_dir() {
            count += 1;
        } else if entry.file_name() != ".DS_Store" {
            return None;
        }
    }
    Some(count)
}

fn settings(path: &Path) -> Option<Value> {
    let f = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .ok()?;
    if !f.metadata().ok()?.is_file() {
        return None;
    }
    let mut b = Vec::new();
    f.take(65537).read_to_end(&mut b).ok()?;
    if b.len() > 65536 {
        return None;
    }
    let v: Value = serde_json::from_slice(&b).ok()?;
    (v.is_object() && valid(&v)).then_some(v)
}

fn inventory(root: &Path) -> Result<Value, ()> {
    if !root.is_absolute()
        || root.parent().is_none()
        || root.components().any(|x| x == Component::ParentDir)
    {
        return Err(());
    }
    let root = root.components().collect::<std::path::PathBuf>();
    if kind(&root) != "directory" {
        return Err(());
    }
    let file = |name: &str| match kind(&root.join(name)) {
        "directory" => "unsafe",
        v => v,
    };
    let workspace = store(&root.join("hyperidle-pg"));
    let runner = store(&root.join("runner-pg"));
    let mut config = file("config.json");
    let mut cfg = Value::Null;
    if config == "file" {
        if let Some(v) = settings(&root.join("config.json")) {
            cfg = v;
        } else {
            config = "invalid";
        }
    }
    // Electron never writes "local": a profile without a mode, or without a config, is local.
    let mode = match (config, cfg["backendMode"].as_str()) {
        ("file", Some("shared")) => "shared",
        ("file" | "absent", _) => "local",
        _ => "unknown",
    };
    let server = cfg["serverUrl"].is_string();
    let local = file("secrets.json");
    let remote = file("credentials.json");
    let plugins = root.join("installed-plugins");
    let mut plugin_kind = kind(&plugins);
    let mut count = None;
    if plugin_kind == "directory" {
        count = plugin_count(&plugins);
        if count.is_none() {
            plugin_kind = "unsafe";
        }
    } else if plugin_kind == "file" {
        plugin_kind = "unsafe";
    }
    let native = ["joined.json", "workspace-id", "postgres", "runner", "key"]
        .iter()
        .any(|n| kind(&root.join(n)) != "absent");
    let legacy = file("window-state.json");
    let [local_storage, indexed_db] =
        ["Local Storage", "IndexedDB"].map(|name| match kind(&root.join(name)) {
            "file" => "unsafe",
            v => v,
        });
    let ambiguous = native
        || [plugin_kind, legacy, local_storage, indexed_db].contains(&"unsafe")
        || !matches!(runner, "marked" | "absent")
        || match mode {
            "local" => workspace != "marked" || local != "file" || remote != "absent" || server,
            "shared" => workspace != "absent" || local != "absent" || !server || remote != "file",
            _ => true,
        };
    Ok(
        json!({"workspace":workspace,"runner":runner,"mode":mode,"config":config,
        "serverConfigured":server,"windowState":cfg["windowState"].is_object(),
        "loginItemSet":cfg["loginItemSet"].as_bool(),"legacyWindow":legacy,
        "localSecrets":local,"protectedCredentials":remote,"plugins":plugin_kind,"pluginEntries":count,
        "localStorage":local_storage,"indexedDb":indexed_db,
        "nativeMarkers":native,"ambiguous":ambiguous}),
    )
}
fn main() {
    let mut args = std::env::args_os().skip(1);
    if let Some(path) = args.next()
        && args.next().is_none()
        && let Ok(report) = inventory(Path::new(&path))
    {
        println!("{report}");
        return;
    }
    eprintln!("Expected one absolute path to an offline Electron profile copy");
    std::process::exit(2)
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    fn cluster(dir: &Path) {
        fs::create_dir_all(dir.join("global")).unwrap();
        fs::write(dir.join("PG_VERSION"), "18\n").unwrap();
        fs::write(dir.join("global/pg_control"), "control").unwrap();
    }
    #[test]
    fn distinct_stores_and_settings_without_personal_data() {
        let copy = tempfile::tempdir().unwrap();
        let p = copy.path();
        cluster(&p.join("runner-pg"));
        fs::create_dir_all(p.join("installed-plugins/private-name")).unwrap();
        fs::write(p.join("installed-plugins/.DS_Store"), "finder").unwrap();
        fs::write(p.join("credentials.json"), "private-key").unwrap();
        fs::write(p.join("config.json"),r#"{"serverUrl":"https://private-host","backendMode":"shared","loginItemSet":false,"windowState":{"x":123}}"#).unwrap();
        let v = inventory(p).unwrap();
        assert_eq!(v["mode"], "shared");
        assert_eq!(v["runner"], "marked");
        assert_eq!(v["workspace"], "absent");
        assert_eq!(v["pluginEntries"], 1);
        assert_eq!(v["protectedCredentials"], "file");
        assert_eq!(v["windowState"], true);
        assert_eq!(v["loginItemSet"], false);
        assert_eq!(v["serverConfigured"], true);
        assert!(!v.to_string().contains("private"));
        assert_eq!(fs::read_dir(p).unwrap().count(), 4);
        assert_eq!(
            fs::read_to_string(p.join("credentials.json")).unwrap(),
            "private-key"
        );
        fs::create_dir(p.join("hyperidle-pg")).unwrap();
        assert_eq!(inventory(p).unwrap()["workspace"], "incomplete");
        assert_eq!(inventory(p).unwrap()["ambiguous"], true);
    }
    #[test]
    fn rejects_links_and_mixed_profiles() {
        let copy = tempfile::tempdir().unwrap();
        let p = copy.path();
        symlink(p, p.join("copy")).unwrap();
        assert!(inventory(&p.join("copy/")).is_err());
        for name in ["installed-plugins", "hyperidle-pg", "config.json"] {
            symlink(p, p.join(name)).unwrap();
        }
        let v = inventory(p).unwrap();
        assert_eq!(v["workspace"], "unsafe");
        assert_eq!(v["config"], "unsafe");
        assert_eq!(v["plugins"], "unsafe");
        assert!(v["pluginEntries"].is_null());
        assert_eq!(v["ambiguous"], true);
    }
    #[test]
    fn local_partial_and_corrupt_copies() {
        let copy = tempfile::tempdir().unwrap();
        let p = copy.path();
        fs::write(p.join("config.json"), "{").unwrap();
        assert_eq!(inventory(p).unwrap()["config"], "invalid");
        fs::write(p.join("config.json"), r#"{"backendMode":"local"}"#).unwrap();
        cluster(&p.join("hyperidle-pg"));
        fs::write(p.join("secrets.json"), "secret").unwrap();
        assert_eq!(inventory(p).unwrap()["localSecrets"], "file");
        assert_eq!(inventory(p).unwrap()["ambiguous"], false);
        fs::write(p.join("joined.json"), "{}").unwrap();
        assert_eq!(inventory(p).unwrap()["ambiguous"], true);
    }
    #[test]
    fn unset_mode_is_local_like_electron() {
        let copy = tempfile::tempdir().unwrap();
        let p = copy.path();
        cluster(&p.join("hyperidle-pg"));
        fs::write(p.join("secrets.json"), "secret").unwrap();
        // Electron only ever writes "shared"; local profiles have null or no config.
        assert_eq!(inventory(p).unwrap()["mode"], "local");
        assert_eq!(inventory(p).unwrap()["ambiguous"], false);
        for body in [r#"{"backendMode":null,"serverUrl":null}"#, "{}"] {
            fs::write(p.join("config.json"), body).unwrap();
            assert_eq!(inventory(p).unwrap()["mode"], "local");
            assert_eq!(inventory(p).unwrap()["ambiguous"], false);
        }
    }
    #[test]
    fn settings_electron_rejects_are_invalid() {
        let copy = tempfile::tempdir().unwrap();
        let p = copy.path();
        fs::write(p.join("credentials.json"), "key").unwrap();
        for bad in [
            r#""serverUrl":"private-host""#,
            r#""serverUrl":7"#,
            r#""serverUrl":"https://h","loginItemSet":"yes""#,
            r#""serverUrl":"https://h","windowState":{"width":"wide"}"#,
            r#""serverUrl":"https://h","windowState":null"#,
        ] {
            let body = format!(r#"{{"backendMode":"shared",{bad}}}"#);
            fs::write(p.join("config.json"), body).unwrap();
            let v = inventory(p).unwrap();
            assert_eq!(v["config"], "invalid", "{bad}");
            assert_eq!(v["mode"], "unknown", "{bad}");
            assert_eq!(v["ambiguous"], true, "{bad}");
        }
        fs::write(p.join("config.json"), r#"{"backendMode":"other"}"#).unwrap();
        assert_eq!(inventory(p).unwrap()["config"], "invalid");
    }
    #[test]
    fn partial_clusters_are_incomplete() {
        let copy = tempfile::tempdir().unwrap();
        let p = copy.path();
        fs::write(p.join("secrets.json"), "secret").unwrap();
        let pg = p.join("hyperidle-pg");
        cluster(&pg);
        fs::write(pg.join("PG_VERSION"), "").unwrap();
        assert_eq!(inventory(p).unwrap()["workspace"], "incomplete");
        fs::write(pg.join("PG_VERSION"), "18").unwrap();
        fs::remove_file(pg.join("global/pg_control")).unwrap();
        assert_eq!(inventory(p).unwrap()["workspace"], "incomplete");
        assert_eq!(inventory(p).unwrap()["ambiguous"], true);
        fs::remove_dir(pg.join("global")).unwrap();
        let other = tempfile::tempdir().unwrap();
        cluster(other.path());
        symlink(other.path().join("global"), pg.join("global")).unwrap();
        assert_eq!(inventory(p).unwrap()["workspace"], "unsafe");
    }
    #[test]
    fn plugin_and_browser_links_are_ambiguous() {
        let copy = tempfile::tempdir().unwrap();
        let p = copy.path();
        cluster(&p.join("hyperidle-pg"));
        fs::write(p.join("secrets.json"), "secret").unwrap();
        fs::create_dir_all(p.join("installed-plugins/one")).unwrap();
        assert_eq!(inventory(p).unwrap()["pluginEntries"], 1);
        assert_eq!(inventory(p).unwrap()["ambiguous"], false);
        symlink(p, p.join("installed-plugins/two")).unwrap();
        let v = inventory(p).unwrap();
        assert_eq!(v["plugins"], "unsafe");
        assert!(v["pluginEntries"].is_null());
        assert_eq!(v["ambiguous"], true);
        fs::remove_file(p.join("installed-plugins/two")).unwrap();
        for name in ["Local Storage", "IndexedDB", "window-state.json"] {
            symlink(p, p.join(name)).unwrap();
            assert_eq!(inventory(p).unwrap()["ambiguous"], true, "{name}");
            fs::remove_file(p.join(name)).unwrap();
        }
    }
}
