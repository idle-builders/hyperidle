//! Makes a profile holding the demo company and opens the native app on it as Finn.
//! `hyperidle-parity <empty directory>`, see `tools/parity/demo.sh`.
use hyperidle_parity::{FINN_KEY, load, world, write_files};
use hyperidle_storage::{
    Store,
    cluster::{Cluster, Mode},
    migrate,
};
use std::{
    env, fs,
    io::Write,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    process::Command,
    thread,
    time::{Duration, Instant},
};
use time::OffsetDateTime;

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

fn main() -> Result {
    let profile = PathBuf::from(env::args_os().nth(1).ok_or("Expected an empty directory")?);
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
    let world = world(OffsetDateTime::now_utc(), &profile)?;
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
    }
    cluster.stop()?;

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
