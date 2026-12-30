//! Makes a profile holding the demo company and opens the native app on it as Finn.
//! `hyperidle-parity <empty directory>`, see `tools/parity/demo.sh`. With a moment,
//! `hyperidle-parity <empty directory> <RFC 3339>`, the company is as of then, its rows
//! are also written to `world.json` there, and nothing opens: `tools/parity/pictures.mjs`.
use hyperidle_domain::dates;
use hyperidle_parity::{FINN_KEY, load, world, write_files};
use hyperidle_storage::{
    Store,
    cluster::{Cluster, Mode},
    migrate,
};
use std::{
    env,
    ffi::OsString,
    fs,
    io::Write,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    process::Command,
    thread,
    time::{Duration, Instant, SystemTime},
};

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

fn parse_args(args: &[OsString]) -> Result<(PathBuf, Option<SystemTime>)> {
    match args {
        [profile] => Ok((PathBuf::from(profile), None)),
        [profile, moment] => {
            let parsed = moment
                .to_str()
                .and_then(dates::parse_rfc3339)
                .ok_or("Expected an RFC 3339 moment such as 2030-01-07T10:00:00Z")?;
            Ok((PathBuf::from(profile), Some(parsed.0)))
        }
        _ => Err("Use: hyperidle-parity <empty directory> [RFC 3339 moment]".into()),
    }
}

fn main() -> Result {
    // SAFETY: nothing has started a thread yet.
    unsafe { hyperidle_pg::forget_environment() };
    let args: Vec<_> = env::args_os().skip(1).collect();
    let (profile, moment) = parse_args(&args)?;
    if !profile.is_absolute() || fs::read_dir(&profile)?.next().is_some() {
        return Err("Expected an absolute path to an empty directory".into());
    }
    let postgres = PathBuf::from(env::var_os("HYPERIDLE_PG_BIN").ok_or("Set HYPERIDLE_PG_BIN")?);
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let exe = env::current_exe()?;
    let bin = exe.parent().ok_or("Missing binaries")?;

    fs::set_permissions(&profile, fs::Permissions::from_mode(0o700))?;
    for (name, text) in [
        ("workspace-id", "00000000-0000-4000-8000-000000000001"),
        ("key", FINN_KEY),
    ] {
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(profile.join(name))?
            .write_all(text.as_bytes())?;
    }
    let mut world = world(moment.unwrap_or_else(SystemTime::now), &profile)?;
    // Pictures of the bell's list: nothing in it unread, or nothing in it.
    match env::var("HYPERIDLE_PARITY_INBOX").as_deref() {
        Ok("read") => {
            for row in world["workspace"]["inbox"]
                .as_array_mut()
                .ok_or("No inbox")?
            {
                row["read_at"] = row["created_at"].clone();
            }
        }
        Ok("none") => {
            let tables = world["workspace"].as_object_mut().ok_or("No workspace")?;
            tables.remove("inbox");
        }
        _ => {}
    }
    // Rows one screen needs beyond the demo company, table by table.
    if let Some(path) = env::var_os("HYPERIDLE_PARITY_ROWS").filter(|p| !p.is_empty()) {
        let extra: serde_json::Value = serde_json::from_slice(&fs::read(path)?)?;
        for (table, rows) in extra.as_object().ok_or("Expected tables")? {
            let rows = rows.as_array().ok_or("Expected rows")?;
            world["workspace"][table]
                .as_array_mut()
                .ok_or("Unknown table")?
                .extend_from_slice(rows);
        }
    }
    write_files(&world, &profile)?;
    let cluster = Cluster::start(&postgres, &profile, Mode::Local)?;
    for (database, store, folder, mut client) in [
        (
            "workspace",
            Store::LocalWorkspace,
            "framework/db/drizzle",
            cluster.workspace()?,
        ),
        (
            "runner",
            Store::Runner,
            "framework/runner-db/drizzle",
            cluster.runner()?,
        ),
    ] {
        migrate(&mut client, store, &repo.join(folder))?;
        load(&mut client, &world, database)?;
        if moment.is_some() && database == "workspace" {
            // Opening a thing marks it read. A picture must not change the next one.
            client.batch_execute(
                "CREATE FUNCTION parity_keep() RETURNS trigger LANGUAGE plpgsql
                     AS 'BEGIN RETURN NULL; END';
                 CREATE TRIGGER parity_keep BEFORE UPDATE ON inbox
                     FOR EACH ROW EXECUTE FUNCTION parity_keep()",
            )?;
        }
    }
    cluster.stop()?;
    if moment.is_some() {
        fs::write(profile.join("world.json"), world.to_string())?;
        return Ok(());
    }

    let mut host = Command::new(bin.join("hyperidle-host"))
        .arg(&profile)
        .env("HYPERIDLE_RESOURCES", &repo)
        .env("HYPERIDLE_BIN_DIR", bin)
        .spawn()?;
    let started = Instant::now();
    let window = loop {
        if profile.join("connection.json").exists() {
            break Command::new(bin.join("hyperidle-native"))
                .arg("--profile")
                .arg(&profile)
                .status();
        }
        if host.try_wait()?.is_some() || started.elapsed() > Duration::from_secs(60) {
            break Err(std::io::Error::other("The workspace did not start"));
        }
        thread::sleep(Duration::from_millis(100));
    };
    // SAFETY: the unreaped child still owns its process id.
    unsafe { libc::kill(host.id() as libc::pid_t, libc::SIGTERM) };
    host.wait()?;
    if !window?.success() {
        return Err("The app closed with an error".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_args_handles_optional_moment() {
        let os = |s: &str| OsString::from(s);
        let (dir, moment) = parse_args(&[os("/tmp/p")]).unwrap();
        assert_eq!(dir, PathBuf::from("/tmp/p"));
        assert!(moment.is_none());

        let (dir, moment) = parse_args(&[os("/tmp/p"), os("2030-01-07T10:00:00Z")]).unwrap();
        assert_eq!(dir, PathBuf::from("/tmp/p"));
        assert_eq!(dates::utc(moment.unwrap()).year, 2030);

        let err = parse_args(&[os("/tmp/p"), os("not-a-date")]).unwrap_err();
        assert!(err.to_string().contains("RFC 3339"));
        assert!(parse_args(&[]).is_err());
        assert!(parse_args(&[os("/tmp/p"), os("2030-01-07T10:00:00Z"), os("extra")]).is_err());
    }
}
