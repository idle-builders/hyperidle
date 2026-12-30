//! `DATABASE_URL`, with the old server's choices for TLS.
use hyperidle_domain::temp::TempDir;
use hyperidle_http::form_decode;
use hyperidle_pg::{Client, Config, SslMode};
use std::{env, ffi::OsString, fs, time::Duration};
use tokio::{sync::mpsc::UnboundedReceiver, task::JoinHandle};

/// What is read here and not left to libpq. A client certificate was never used.
const TLS_PARAMETERS: [&str; 4] = ["sslmode", "sslrootcert", "sslcert", "sslkey"];

/// The address, and the file made for it, which lives as long as connections are opened.
pub type Database = (Config, Option<TempDir>);

pub fn database() -> Result<Database, &'static str> {
    let url = match env::var("DATABASE_URL") {
        Ok(u) if !u.trim().is_empty() => u,
        Ok(_) | Err(env::VarError::NotPresent) => return Err("Missing DATABASE_URL"),
        Err(env::VarError::NotUnicode(_)) => return Err("Invalid DATABASE_URL"),
    };
    hyperidle_pg::load().map_err(|why| {
        hyperidle_domain::log::error("server", &why, serde_json::Value::Null);
        "Workspace unavailable"
    })?;
    parse(&url, env::var_os("SSL_CERT_FILE"))
}

fn parse(url: &str, cert_file: Option<OsString>) -> Result<Database, &'static str> {
    let is_url = url.starts_with("postgres://") || url.starts_with("postgresql://");
    let (mut mode, mut root) = (None, None);
    let mut rest = url.to_owned();
    if let Some((base, query)) = url.split_once('?').filter(|_| is_url) {
        // As a URL is read: a fragment, outer blanks, tabs and line ends are not part of it.
        let asked = query
            .split('#')
            .next()
            .unwrap_or_default()
            .trim_end_matches(|c| c <= ' ')
            .replace(['\t', '\n', '\r'], "");
        for (name, value) in form_decode(&asked) {
            match &*name {
                "sslmode" => mode = mode.or(Some(value)),
                "sslrootcert" => root = root.or(Some(value)),
                _ => {}
            }
        }
        let kept: Vec<_> = query
            .split('&')
            .filter(|p| !TLS_PARAMETERS.contains(&p.split('=').next().unwrap_or_default()))
            .collect();
        rest = if kept.is_empty() {
            base.to_owned()
        } else {
            format!("{base}?{}", kept.join("&"))
        };
    }
    let mut config = rest.parse::<Config>().map_err(|_| "Invalid DATABASE_URL")?;
    if !is_url {
        match config.get_ssl_mode() {
            SslMode::Require => mode = Some("require".into()),
            SslMode::VerifyCa | SslMode::VerifyFull => return Err("Invalid DATABASE_URL"),
            SslMode::Disable | SslMode::Prefer => {}
        }
    }
    let mut made = None;
    match mode.as_deref() {
        None | Some("" | "disable") => {
            config.ssl_mode(SslMode::Disable);
        }
        Some(mode) => {
            if !hyperidle_pg::encrypts() {
                return Err("This server's database connection cannot be encrypted on a Mac");
            }
            if matches!(mode, "require" | "prefer" | "allow") {
                config.ssl_mode(SslMode::Require);
            } else {
                config.ssl_mode(if mode == "verify-ca" {
                    SslMode::VerifyCa
                } else {
                    SslMode::VerifyFull
                });
                // A file that cannot be read leaves the computer's own authorities.
                match root.and_then(|path| Some((fs::read(&path).ok()?, path))) {
                    Some((pem, path)) => {
                        if !pem.windows(11).any(|at| at == b"-----BEGIN ") {
                            return Err("Invalid sslrootcert certificate");
                        }
                        config.ssl_root_cert(&path);
                    }
                    // libpq takes `system` only when it checks the name as well.
                    None if mode == "verify-ca" => {
                        let (file, dir) = authorities(cert_file)?;
                        config.ssl_root_cert(&file);
                        made = dir;
                    }
                    None => {
                        config.ssl_root_cert("system");
                    }
                }
            }
        }
    }
    config.connect_timeout(Duration::from_secs(30));
    Ok((config, made))
}

/// The computer's own authorities as one file: the image's list, and `SSL_CERT_FILE` beside it.
fn authorities(cert_file: Option<OsString>) -> Result<(String, Option<TempDir>), &'static str> {
    const LIST: &str = "/etc/ssl/certs/ca-certificates.crt";
    let Some(mut pem) = cert_file.and_then(|path| fs::read(path).ok()) else {
        return Ok((LIST.into(), None));
    };
    let failed = "Cannot set up TLS";
    pem.push(b'\n');
    pem.extend(fs::read(LIST).unwrap_or_default());
    let dir = TempDir::new().map_err(|_| failed)?;
    let file = dir.path().join("authorities.pem");
    fs::write(&file, pem).map_err(|_| failed)?;
    Ok((file.to_str().ok_or(failed)?.into(), Some(dir)))
}

/// A connection in the workspace's schema, and the task that ends when it is lost.
pub async fn connect(
    config: &Config,
    schema: Option<&str>,
) -> Result<(Client, JoinHandle<Result<(), hyperidle_pg::Error>>), &'static str> {
    let (db, driver) = config.connect().await.map_err(unavailable)?;
    let driver = tokio::spawn(driver);
    set_schema(&db, schema).await?;
    Ok((db, driver))
}

/// The same, hearing the notifications of what it listens to.
pub async fn connect_listening(
    config: &Config,
    schema: Option<&str>,
) -> Result<(Client, UnboundedReceiver<String>), &'static str> {
    let (db, driver, heard) = config.connect_listening().await.map_err(unavailable)?;
    tokio::spawn(driver);
    set_schema(&db, schema).await?;
    Ok((db, heard))
}

async fn set_schema(db: &Client, schema: Option<&str>) -> Result<(), &'static str> {
    if let Some(name) = schema {
        db.query_one(crate::SET_SCHEMA, &[&name])
            .await
            .map_err(|_| "Cannot set schema")?;
        let current: Option<String> = db
            .query_one("SELECT current_schema()::text", &[])
            .await
            .map_err(|_| "Cannot read schema")?
            .get(0);
        if current.as_deref() != Some(name) {
            return Err("Missing workspace schema");
        }
    }
    Ok(())
}

/// Takes the server's lock for as long as this connection lasts, waiting out a migration that
/// holds it, and refuses a database this server does not fit.
pub async fn admit(db: &Client) -> Result<(), &'static str> {
    db.query_one(
        "SELECT pg_advisory_lock_shared($1,hashtext(current_schema()))",
        &[&hyperidle_storage::SERVER_LOCK_NAMESPACE],
    )
    .await
    .map_err(unavailable)?;
    let required = "Workspace migrations required";
    // A shared workspace keeps its history in its own schema, a local one in `drizzle`.
    let history: Option<String> = db
        .query_one(
            "SELECT COALESCE(to_regclass(quote_ident(current_schema())||'.__drizzle_migrations'),
                             CASE WHEN current_schema()='public' THEN to_regclass('drizzle.__drizzle_migrations') END)::text",
            &[],
        )
        .await
        .map_err(|_| required)?
        .get(0);
    let own = hyperidle_storage::last_workspace_migration().ok_or(required)?;
    // Read through JSON: a history from before the column has no migration that only adds.
    let sql = format!(
        "SELECT COALESCE(bool_or(created_at=$1),false),
                COALESCE(bool_or(created_at>$1 AND to_jsonb(h)->>'adds' IS DISTINCT FROM 'true'),false)
         FROM {} h",
        history.ok_or(required)?
    );
    let row = db.query_one(&sql, &[&own]).await.map_err(|_| required)?;
    match (row.get(0), row.get(1)) {
        (false, _) => Err(required),
        (true, true) => Err("Workspace database is newer than this server"),
        (true, false) => Ok(()),
    }
}

/// The same, but the database itself refuses every write on it.
pub async fn connect_reader(
    config: &Config,
    schema: Option<&str>,
) -> Result<(Client, JoinHandle<Result<(), hyperidle_pg::Error>>), &'static str> {
    let (db, driver) = connect(config, schema).await?;
    db.batch_execute("SET default_transaction_read_only=on")
        .await
        .map_err(unavailable)?;
    Ok((db, driver))
}

/// Why the database could not be reached. Neither the address nor the password is in it.
pub fn unavailable(error: hyperidle_pg::Error) -> &'static str {
    let reason = hyperidle_storage::reason(&error);
    hyperidle_domain::log::error("server", &reason, serde_json::Value::Null);
    "Workspace unavailable"
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    #[ignore = "requires disposable PostgreSQL"]
    async fn the_database_refuses_a_write_on_a_reading_connection() {
        let url = std::env::var("HYPERIDLE_TEST_PG").unwrap();
        let (config, _) = super::parse(&url, None).unwrap();
        let (db, _) = super::connect_reader(&config, None).await.unwrap();
        let refused = db.batch_execute("CREATE TABLE written(id int)").await;
        assert_eq!(
            refused.unwrap_err().code(),
            Some(&hyperidle_pg::error::SqlState::READ_ONLY_SQL_TRANSACTION)
        );
    }
}
