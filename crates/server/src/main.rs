//! API process for an already migrated workspace.
use hyperidle_server::{BundledPlugins, Inbox, router};
use std::{
    env,
    ffi::OsString,
    io::{self, Write},
    net::{Ipv4Addr, Ipv6Addr},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::{
    net::TcpListener,
    signal::unix::{SignalKind, signal},
    sync::{RwLock, oneshot},
};

mod database;
use database::{database, unavailable};

/// The release the Mac app is built from; it joins servers of the same major number.
const VERSION: &str = env!("CARGO_PKG_VERSION");
const SET_SCHEMA: &str = "SELECT set_config('search_path',quote_ident($1),false)";

fn main() -> Result<(), &'static str> {
    // The host transfers fd 3 at exec. Take it before runtime initialization.
    let parent = unsafe { hyperidle_storage::parent_pipe()? };
    let mut args: Vec<_> = env::args_os().skip(1).collect();
    let loopback = args.iter().any(|a| a == "--loopback");
    args.retain(|a| a != "--loopback");
    match args.as_slice() {
        [] => serve(parent, None, loopback),
        [flag, name] if flag == "--shared-schema" && parent.is_none() => {
            serve(parent, Some(schema_name(name)?), loopback)
        }
        // Without a name, the schema the connection is already in.
        [flag, path] if flag == "--migrate-shared" && parent.is_none() => {
            migrate_shared(None, Path::new(path))
        }
        [flag, name, path] if flag == "--migrate-shared" && parent.is_none() => {
            migrate_shared(Some(&schema_name(name)?), Path::new(path))
        }
        _ => Err("Invalid arguments"),
    }
}

fn schema_name(name: &OsString) -> Result<String, &'static str> {
    name.to_str()
        .filter(|s| {
            !s.is_empty()
                && s.len() <= 63
                && !s.starts_with("pg_")
                && *s != "information_schema"
                && *s != "drizzle"
                && s.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        })
        .map(str::to_owned)
        .ok_or("Invalid schema arguments")
}

fn migrate_shared(name: Option<&str>, path: &Path) -> Result<(), &'static str> {
    let (config, tls) = database()?;
    let mut db = postgres::Config::from(config)
        .connect(tls)
        .map_err(unavailable)?;
    if let Some(name) = name {
        db.query_one(SET_SCHEMA, &[&name])
            .map_err(|_| "Cannot set schema")?;
        let current: Option<String> = db
            .query_one("SELECT current_schema()::text", &[])
            .map_err(|_| "Cannot read schema")?
            .get(0);
        if current.as_deref() != Some(name) {
            return Err("Missing workspace schema");
        }
    }
    let n = hyperidle_storage::migrate(&mut db, hyperidle_storage::Store::SharedWorkspace, path)
        .map_err(|err| {
            let cause = err
                .downcast_ref()
                .map_or_else(|| err.to_string(), hyperidle_storage::reason);
            hyperidle_domain::log::error("server", &cause, serde_json::Value::Null);
            if cause.starts_with("migration 0135_provider_identity failed:") {
                "Provider identity migration failed. Email-based shared workspaces need a fresh schema."
            } else {
                "Workspace migration failed"
            }
        })?;
    println!("{n}");
    Ok(())
}

/// A variable that is set to something.
fn setting(name: &str) -> Option<OsString> {
    env::var_os(name).filter(|value| !value.is_empty())
}

/// A UTF-8 variable with at least one non-space character.
fn non_blank(name: &str, invalid: &'static str) -> Result<Option<String>, &'static str> {
    match env::var(name) {
        Ok(value) if !value.trim().is_empty() => Ok(Some(value)),
        Ok(_) | Err(env::VarError::NotPresent) => Ok(None),
        Err(env::VarError::NotUnicode(_)) => Err(invalid),
    }
}

/// Anything but a port number means the usual one. 0 takes any free port.
fn port(raw: Option<OsString>) -> u16 {
    raw.and_then(|v| v.to_str()?.trim().parse().ok())
        .unwrap_or(3001)
}

/// On every interface, as a container needs, unless told to stay on this computer.
async fn listen(loopback: bool, port: u16) -> io::Result<TcpListener> {
    if loopback {
        return TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await;
    }
    match TcpListener::bind((Ipv6Addr::UNSPECIFIED, port)).await {
        // A computer without IPv6 listens on IPv4 alone.
        Err(error) if error.kind() != io::ErrorKind::AddrInUse => {
            TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)).await
        }
        bound => bound,
    }
}

#[tokio::main]
async fn serve(
    parent: Option<std::fs::File>,
    schema: Option<String>,
    loopback: bool,
) -> Result<(), &'static str> {
    let supervised = parent.is_some();
    let (lost, mut closed) = oneshot::channel();
    if let Some(mut file) = parent {
        std::thread::spawn(move || {
            let _ = io::copy(&mut file, &mut io::sink());
            let _ = lost.send(());
        });
    }

    let port = port(env::var_os("PORT"));
    let key = non_blank("HYPERIDLE_API_KEY", "Invalid HYPERIDLE_API_KEY")?
        .ok_or("HYPERIDLE_API_KEY is required. Set it in your environment.")?;
    let version = non_blank("HYPERIDLE_VERSION", "Invalid HYPERIDLE_VERSION")?
        .unwrap_or_else(|| VERSION.into());
    // Sign-in needs both; with either missing nobody can join.
    let sign_in = match (
        setting("HYPERIDLE_SIGN_IN_ISSUER"),
        setting("HYPERIDLE_SIGN_IN_CLIENT_ID"),
    ) {
        (Some(issuer), Some(client)) => match (issuer.into_string(), client.into_string()) {
            (Ok(issuer), Ok(client)) => Some((issuer, client)),
            _ => return Err("Invalid sign-in configuration"),
        },
        _ => None,
    };
    if schema.is_some() && sign_in.is_none() {
        return Err("Shared schema requires sign-in configuration");
    }

    let (config, tls) = database()?;
    let (db, driver) = config.connect(tls).await.map_err(unavailable)?;
    let driver = tokio::spawn(driver);
    if let Some(name) = schema {
        db.query_one(SET_SCHEMA, &[&name])
            .await
            .map_err(|_| "Cannot set schema")?;
        let current: Option<String> = db
            .query_one("SELECT current_schema()::text", &[])
            .await
            .map_err(|_| "Cannot read schema")?
            .get(0);
        if current.as_ref() != Some(&name) {
            return Err("Missing workspace schema");
        }
    }
    db.batch_execute(
        "SELECT id,key_hash,runner_device_hash,oidc_issuer,oidc_subject FROM users LIMIT 0;
         SELECT user_id,key_hash,issuer,subject,sid,issued FROM device_sessions LIMIT 0;
         SELECT issuer,subject,sid,issued FROM provider_logouts LIMIT 0;
         SELECT step_id FROM pending_workflow_events LIMIT 0;
         SELECT next_run_at FROM workflow_steps LIMIT 0;
         SELECT key FROM write_receipts LIMIT 0;
         SELECT seq FROM plugin_contributions LIMIT 0;
         SELECT seq FROM workflows LIMIT 0",
    )
    .await
    .map_err(|_| "Workspace migrations required")?;
    db.execute(
        "INSERT INTO users(id,name,kind,role,status,created_at)
         VALUES('system:propagation','HyperIdle','ai','system','active',
                to_char(clock_timestamp() AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"'))
         ON CONFLICT(id) DO NOTHING",
        &[],
    )
    .await
    .map_err(|_| "Cannot initialize workspace")?;

    let inbox = Inbox::new(Arc::new(RwLock::new(db)));
    let (mut app, shared) = match sign_in {
        Some((issuer, client)) => (
            hyperidle_server::shared_router(inbox.clone(), &key, &version, &issuer, &client)?,
            true,
        ),
        None => (router(inbox.clone(), &key, &version)?, false),
    };
    // The plugins that ship with the server, and where installs keep their files.
    let bundled = setting("HYPERIDLE_BUNDLED_PLUGINS_DIR").map_or_else(
        || concat!(env!("CARGO_MANIFEST_DIR"), "/../../plugins").into(),
        Into::into,
    );
    let installed = setting("HYPERIDLE_INSTALLED_PLUGINS_DIR")
        .map_or_else(|| "installed-plugins".into(), PathBuf::from);
    app = app
        .layer(axum::Extension(BundledPlugins(bundled)))
        .layer(axum::Extension(hyperidle_server::PluginStorage {
            base: std::path::absolute(installed).ok(),
            shared,
        }));

    let mut term = signal(SignalKind::terminate()).map_err(|_| "Cannot listen for SIGTERM")?;
    let mut interrupt = signal(SignalKind::interrupt()).map_err(|_| "Cannot listen for SIGINT")?;
    let listener = listen(loopback, port)
        .await
        .map_err(|_| "Cannot bind API port")?;
    inbox
        .end_abandoned_huddles()
        .await
        .map_err(|_| "Workspace unavailable")?;
    let addr = listener.local_addr().map_err(|_| "Missing API address")?;

    let (shutdown, stop) = oneshot::channel();
    let (stop_clock, clock) = oneshot::channel();
    let (stop_events, events) = oneshot::channel();
    let (stop_cleanup, cleanup) = oneshot::channel();
    let mut http = tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async {
                let _ = stop.await;
            })
            .await
    });
    let clock = inbox.run_workflows_until(clock);
    let events = inbox.run_events_until(events);
    let cleanup = inbox.run_cleanup_until(cleanup);
    tokio::pin!(clock, events, cleanup);
    {
        let mut stdout = io::stdout().lock();
        writeln!(stdout, "{addr}")
            .and_then(|()| stdout.flush())
            .map_err(|_| "Cannot report API address")?;
    }
    tokio::select! {
        _ = term.recv() => {},
        _ = &mut closed, if supervised => {},
        _ = interrupt.recv() => {},
        _ = driver => return Err("Workspace disconnected"),
        _ = &mut clock => return Err("Workflow clock stopped"),
        _ = &mut events => return Err("Workflow delivery stopped"),
        _ = &mut cleanup => return Err("Clean-up stopped"),
        _ = &mut http => return Err("API listener stopped"),
    }
    let _ = shutdown.send(());
    let _ = stop_clock.send(());
    let _ = stop_events.send(());
    let _ = stop_cleanup.send(());
    tokio::time::timeout(Duration::from_secs(20), async {
        let (http, ..) = tokio::join!(http, clock, events, cleanup);
        http.map_err(|_| "Worker stopped unexpectedly")?
            .map_err(|_| "Failed to drain API")
    })
    .await
    .map_err(|_| "Timed out draining server")?
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn listens_on_every_interface_unless_told_to_stay_here() {
        for loopback in [false, true] {
            let ip = super::listen(loopback, 0)
                .await
                .unwrap()
                .local_addr()
                .unwrap()
                .ip();
            assert_eq!(ip.is_unspecified(), !loopback, "{ip}");
            assert_eq!(ip.is_loopback(), loopback, "{ip}");
        }
    }

    #[test]
    fn port_falls_back_as_before() {
        for (raw, want) in [
            (None, 3001),
            (Some(""), 3001),
            (Some("web"), 3001),
            (Some("-1"), 3001),
            (Some("70000"), 3001),
            (Some("0"), 0),
            (Some(" 8080 "), 8080),
        ] {
            assert_eq!(super::port(raw.map(Into::into)), want, "{raw:?}");
        }
    }
}
