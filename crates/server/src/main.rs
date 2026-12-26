//! Local API process for an already migrated workspace.
use hyperidle_server::{BundledPlugins, Inbox, router};
use std::{
    env,
    io::{self, Write},
    net::{IpAddr, Ipv4Addr},
    sync::Arc,
    time::Duration,
};
use tokio::{
    net::TcpListener,
    signal::unix::{SignalKind, signal},
    sync::{RwLock, oneshot},
};
use tokio_postgres::{
    Config, NoTls,
    config::{Host, SslMode},
};

fn main() -> Result<(), &'static str> {
    // The host transfers fd 3 at exec. Take it before runtime initialization.
    let parent = unsafe { hyperidle_storage::parent_pipe()? };
    let args: Vec<_> = env::args_os().skip(1).collect();
    let schema = |name: &std::ffi::OsString| {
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
    };
    match args.as_slice() {
        [] => serve(parent, None),
        [flag, name] if flag == "--shared-schema" && parent.is_none() => {
            serve(parent, Some(schema(name)?))
        }
        [flag, name, path] if flag == "--migrate-shared" && parent.is_none() => {
            let name = schema(name)?;
            let mut db = postgres::Config::from(database()?)
                .connect(NoTls)
                .map_err(|_| "Workspace unavailable")?;
            db.query_one(SET_SCHEMA, &[&name])
                .map_err(|_| "Cannot set schema")?;
            let current: Option<String> = db
                .query_one("SELECT current_schema()::text", &[])
                .map_err(|_| "Cannot read schema")?
                .get(0);
            if current.as_ref() != Some(&name) {
                return Err("Missing workspace schema");
            }
            let n = hyperidle_storage::migrate(
                &mut db,
                hyperidle_storage::Store::SharedWorkspace,
                std::path::Path::new(path),
            )
            .map_err(|err| if err.to_string().starts_with("migration 0135_provider_identity failed:") {
                "Provider identity migration failed. Email-based shared workspaces need a fresh schema."
            } else { "Workspace migration failed" })?;
            println!("{n}");
            Ok(())
        }
        _ => Err("Invalid arguments"),
    }
}

const SET_SCHEMA: &str = "SELECT set_config('search_path',quote_ident($1),false)";
fn database() -> Result<Config, &'static str> {
    let url = match env::var("DATABASE_URL") {
        Ok(u) if !u.trim().is_empty() => u,
        Ok(_) | Err(env::VarError::NotPresent) => return Err("Missing DATABASE_URL"),
        Err(env::VarError::NotUnicode(_)) => return Err("Invalid DATABASE_URL"),
    };
    let mut config = url.parse::<Config>().map_err(|_| "Invalid DATABASE_URL")?;
    if (config.get_hosts().is_empty() && config.get_hostaddrs().is_empty())
        || config.get_hosts().iter().any(|h| match h {
            Host::Tcp(name) => !name.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback()),
            Host::Unix(_) => false,
        })
        || config.get_hostaddrs().iter().any(|ip| !ip.is_loopback())
    {
        return Err("Expected a local PostgreSQL socket or loopback IP");
    }
    if config.get_ssl_mode() == SslMode::Require {
        return Err("TLS is not supported");
    }
    config.connect_timeout(Duration::from_secs(10));
    Ok(config)
}

#[tokio::main]
async fn serve(parent: Option<std::fs::File>, schema: Option<String>) -> Result<(), &'static str> {
    let supervised = parent.is_some();
    let (lost, mut closed) = oneshot::channel();
    if let Some(mut file) = parent {
        std::thread::spawn(move || {
            let _ = io::copy(&mut file, &mut io::sink());
            let _ = lost.send(());
        });
    }

    let port = match env::var("PORT") {
        Ok(raw) => raw.parse::<u16>().map_err(|_| "Invalid PORT")?,
        Err(env::VarError::NotPresent) => 3001,
        Err(env::VarError::NotUnicode(_)) => return Err("Invalid PORT"),
    };
    let key = match env::var("HYPERIDLE_API_KEY") {
        Ok(k) if !k.trim().is_empty() => k,
        Ok(_) | Err(env::VarError::NotPresent) => return Err("Missing HYPERIDLE_API_KEY"),
        Err(env::VarError::NotUnicode(_)) => return Err("Invalid HYPERIDLE_API_KEY"),
    };
    let version = match env::var("HYPERIDLE_VERSION") {
        Ok(v) => v,
        Err(env::VarError::NotPresent) => String::new(),
        Err(env::VarError::NotUnicode(_)) => return Err("Invalid HYPERIDLE_VERSION"),
    };
    let sign_in = match (
        env::var("HYPERIDLE_SIGN_IN_ISSUER"),
        env::var("HYPERIDLE_SIGN_IN_CLIENT_ID"),
    ) {
        (Ok(issuer), Ok(client)) => Some((issuer, client)),
        (Err(env::VarError::NotPresent), Err(env::VarError::NotPresent)) => None,
        _ => return Err("Incomplete sign-in configuration"),
    };
    if schema.is_some() && sign_in.is_none() {
        return Err("Shared schema requires sign-in configuration");
    }
    let config = database()?;
    let (db, driver) = config
        .connect(NoTls)
        .await
        .map_err(|_| "Workspace unavailable")?;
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
    db.batch_execute("SELECT id,key_hash,runner_device_hash,oidc_issuer,oidc_subject FROM users LIMIT 0; SELECT user_id,key_hash,issuer,subject,sid,issued FROM device_sessions LIMIT 0; SELECT issuer,subject,sid,issued FROM provider_logouts LIMIT 0; SELECT step_id FROM pending_workflow_events LIMIT 0; SELECT next_run_at FROM workflow_steps LIMIT 0; SELECT key FROM write_receipts LIMIT 0; SELECT seq FROM plugin_contributions LIMIT 0; SELECT seq FROM workflows LIMIT 0").await.map_err(|_|"Workspace migrations required")?;
    db.execute("INSERT INTO users(id,name,kind,role,status,created_at) VALUES('system:propagation','HyperIdle','ai','system','active',to_char(clock_timestamp() AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')) ON CONFLICT(id) DO NOTHING",&[]).await.map_err(|_|"Cannot initialize workspace")?;
    let inbox = Inbox::new(Arc::new(RwLock::new(db)));
    let (mut app, shared) = match sign_in {
        Some((issuer, client)) => (
            hyperidle_server::shared_router(inbox.clone(), &key, &version, &issuer, &client)?,
            true,
        ),
        None => (router(inbox.clone(), &key, &version)?, false),
    };
    if let Some(dir) = env::var_os("HYPERIDLE_BUNDLED_PLUGINS_DIR").filter(|d| !d.is_empty()) {
        app = app.layer(axum::Extension(BundledPlugins(dir.into())));
    }
    app = app.layer(axum::Extension(hyperidle_server::PluginStorage {
        base: env::var_os("HYPERIDLE_INSTALLED_PLUGINS_DIR")
            .filter(|d| !d.is_empty())
            .map(Into::into),
        shared,
    }));
    let mut term = signal(SignalKind::terminate()).map_err(|_| "Cannot listen for SIGTERM")?;
    let mut interrupt = signal(SignalKind::interrupt()).map_err(|_| "Cannot listen for SIGINT")?;
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))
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
    let mut http = tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async {
                let _ = stop.await;
            })
            .await
    });
    let clock = inbox.run_workflows_until(clock);
    let events = inbox.run_events_until(events);
    tokio::pin!(clock, events);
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
        _ = &mut http => return Err("API listener stopped"),
    }
    let _ = shutdown.send(());
    let _ = stop_clock.send(());
    let _ = stop_events.send(());
    tokio::time::timeout(Duration::from_secs(20), async {
        let (http, _, _) = tokio::join!(http, clock, events);
        http.map_err(|_| "Worker stopped unexpectedly")?
            .map_err(|_| "Failed to drain API")
    })
    .await
    .map_err(|_| "Timed out draining server")?
}
