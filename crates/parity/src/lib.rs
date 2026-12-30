//! The old app's demo company as data. `tools/parity/world.mjs` writes `world.json`.
use hyperidle_domain::{
    dates::{from_unix_nanos, parse_rfc3339, unix_nanos},
    log::timestamp,
};
use hyperidle_pg::blocking::Client;
use serde_json::Value;
use std::time::SystemTime;
use std::{error::Error, fs, os::unix::fs::symlink, path::Path, process::Command};

/// Keys of Finn, Maya and Builder. Demo constants: they protect nothing.
pub const FINN_KEY: &str = "parity-finn-key";
pub const MAYA_KEY: &str = "parity-maya-key";
pub const BUILDER_KEY: &str = "parity-builder-key";

const WORLD: &str = include_str!("../world.json");

type Result<T = ()> = std::result::Result<T, Box<dyn Error>>;

/// The world with every time moved by `now` minus the moment of seeding, and
/// this computer's folders under `root`.
pub fn world(now: SystemTime, root: &Path) -> Result<Value> {
    let seeded: Value = serde_json::from_str(WORLD)?;
    let (seeded, _) = seeded["seededAt"]
        .as_str()
        .and_then(parse_rfc3339)
        .ok_or("No seededAt")?;
    let root = serde_json::to_string(root.to_str().ok_or("Invalid root")?)?;
    let text =
        shift(WORLD, unix_nanos(now) - unix_nanos(seeded)).replace("$ROOT", root.trim_matches('"'));
    Ok(serde_json::from_str(&text)?)
}

/// Every time the old app wrote looks like `2025-01-31T16:17:00.000Z`, also inside text.
/// `by` is in nanoseconds.
fn shift(text: &str, by: i128) -> String {
    const SHAPE: &[u8] = b"0000-00-00T00:00:00.000Z";
    let mut out = String::with_capacity(text.len());
    let (mut copied, mut at) = (0, 0);
    while at + SHAPE.len() <= text.len() {
        let time = &text.as_bytes()[at..at + SHAPE.len()];
        let found = time.iter().zip(SHAPE).all(|(&b, &s)| match s {
            b'0' => b.is_ascii_digit(),
            _ => b == s,
        });
        let parsed = found
            .then(|| parse_rfc3339(&text[at..at + SHAPE.len()]))
            .flatten();
        let Some((parsed, _)) = parsed else {
            at += 1;
            continue;
        };
        out.push_str(&text[copied..at]);
        out.push_str(&timestamp(from_unix_nanos(unix_nanos(parsed) + by)));
        at += SHAPE.len();
        copied = at;
    }
    out.push_str(&text[copied..]);
    out
}

/// Empties every table of a migrated database and puts in the rows of one of the
/// world's two databases, `"workspace"` or `"runner"`. The plugins' files must be there.
pub fn load(client: &mut Client, world: &Value, database: &str) -> Result {
    let tables = world[database].as_object().ok_or("Unknown database")?;
    let mut tx = client.transaction()?;
    // Rows go in as they were: no triggers, no order between tables.
    tx.batch_execute("SET LOCAL session_replication_role = replica")?;
    let all: Option<String> = tx
        .query_one(
            "SELECT string_agg(quote_ident(tablename), ',') FROM pg_tables
             WHERE schemaname = current_schema()",
            &[],
        )?
        .get(0);
    tx.batch_execute(&format!(
        "TRUNCATE {} RESTART IDENTITY",
        all.ok_or("No tables")?
    ))?;
    // The demo company's plugins still name a folder: taken over as an old workspace's are.
    let old_plugins = tables.contains_key("plugins");
    if old_plugins {
        tx.batch_execute("ALTER TABLE plugins ADD COLUMN install_path text")?;
    }
    for (table, rows) in tables {
        let columns: Vec<_> = rows[0]
            .as_object()
            .ok_or("Empty table")?
            .keys()
            .map(|name| format!("\"{name}\""))
            .collect();
        let columns = columns.join(",");
        tx.execute(
            &format!(
                "INSERT INTO \"{table}\"({columns}) SELECT {columns}
                 FROM jsonb_populate_recordset(NULL::\"{table}\", $1::text::jsonb)"
            ),
            &[&rows.to_string()],
        )?;
    }
    if old_plugins {
        hyperidle_storage::read_in_plugins(&mut tx)?;
        tx.batch_execute("ALTER TABLE plugins DROP COLUMN install_path")?;
    }
    tx.commit()?;
    Ok(())
}

/// Writes the plugin files, the two code folders and the links into the agents' spaces.
pub fn write_files(world: &Value, root: &Path) -> Result {
    let entries = |name: &str| world[name].as_object().ok_or("Missing files");
    for (name, body) in entries("files")? {
        let path = root.join(name);
        fs::create_dir_all(path.parent().ok_or("Invalid file")?)?;
        fs::write(path, body.as_str().ok_or("Invalid file")?)?;
    }
    for (link, target) in entries("links")? {
        let link = root.join(link);
        let repo = root.join(target.as_str().ok_or("Invalid link")?);
        if !repo.join(".git").exists() {
            let author = [
                "-c",
                "user.name=Finn Olsen",
                "-c",
                "user.email=finn@northwind.test",
            ];
            for args in [
                &["init", "-q", "-b", "main"][..],
                &["add", "README.md"],
                &["commit", "-q", "-m", "Start"],
            ] {
                let status = Command::new("git")
                    .args(author)
                    .args(args)
                    .current_dir(&repo)
                    .status()?;
                if !status.success() {
                    return Err("git failed".into());
                }
            }
        }
        fs::create_dir_all(link.parent().ok_or("Invalid link")?)?;
        symlink(repo, link)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn world_shifts_times_and_replaces_root() {
        let (target, _) = parse_rfc3339("2027-02-01T12:00:00.000Z").unwrap();
        let data = world(target, Path::new("/tmp/parity-root")).unwrap();
        assert_eq!(data["seededAt"].as_str(), Some("2027-02-01T12:00:00.000Z"));
        assert!(!data.to_string().contains("$ROOT"));
    }
}
