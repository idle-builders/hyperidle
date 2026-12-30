//! `DATABASE_URL`, with the old server's choices for TLS.
use hyperidle_http::form_decode;
use native_tls::{Certificate, TlsConnector};
use postgres_native_tls::MakeTlsConnector;
use std::{env, fs, time::Duration};
use tokio::task::JoinHandle;
use tokio_postgres::{Client, Config, config::SslMode};

/// What `tokio_postgres` cannot read for itself. A client certificate was never used.
const TLS_PARAMETERS: [&str; 4] = ["sslmode", "sslrootcert", "sslcert", "sslkey"];

pub fn database() -> Result<(Config, MakeTlsConnector), &'static str> {
    let url = match env::var("DATABASE_URL") {
        Ok(u) if !u.trim().is_empty() => u,
        Ok(_) | Err(env::VarError::NotPresent) => return Err("Missing DATABASE_URL"),
        Err(env::VarError::NotUnicode(_)) => return Err("Invalid DATABASE_URL"),
    };
    parse(&url)
}

fn parse(url: &str) -> Result<(Config, MakeTlsConnector), &'static str> {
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
    if !is_url && config.get_ssl_mode() == SslMode::Require {
        mode = Some("require".into());
    }
    let mut tls = TlsConnector::builder();
    match mode.as_deref() {
        None | Some("" | "disable") => {
            config.ssl_mode(SslMode::Disable);
        }
        Some(mode) => {
            config.ssl_mode(SslMode::Require);
            if matches!(mode, "require" | "prefer" | "allow") {
                tls.danger_accept_invalid_certs(true)
                    .danger_accept_invalid_hostnames(true);
            } else {
                // A file that cannot be read leaves the computer's own authorities.
                if let Some(pem) = root.and_then(|path| fs::read(path).ok()) {
                    for certificate in Certificate::stack_from_pem(&pem)
                        .map_err(|_| "Invalid sslrootcert certificate")?
                    {
                        tls.add_root_certificate(certificate);
                    }
                    tls.disable_built_in_roots(true);
                }
                tls.danger_accept_invalid_hostnames(mode == "verify-ca");
            }
        }
    }
    config.connect_timeout(Duration::from_secs(30));
    let tls = tls.build().map_err(|_| "Cannot set up TLS")?;
    Ok((config, MakeTlsConnector::new(tls)))
}

/// A connection in the workspace's schema, and the task that ends when it is lost.
pub async fn connect(
    config: &Config,
    tls: &MakeTlsConnector,
    schema: Option<&str>,
) -> Result<(Client, JoinHandle<Result<(), tokio_postgres::Error>>), &'static str> {
    let (db, driver) = config.connect(tls.clone()).await.map_err(unavailable)?;
    let driver = tokio::spawn(driver);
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
    Ok((db, driver))
}

/// The same, but the database itself refuses every write on it.
pub async fn connect_reader(
    config: &Config,
    tls: &MakeTlsConnector,
    schema: Option<&str>,
) -> Result<(Client, JoinHandle<Result<(), tokio_postgres::Error>>), &'static str> {
    let (db, driver) = connect(config, tls, schema).await?;
    db.batch_execute("SET default_transaction_read_only=on")
        .await
        .map_err(unavailable)?;
    Ok((db, driver))
}

/// Why the database could not be reached. Neither the address nor the password is in it.
pub fn unavailable(error: tokio_postgres::Error) -> &'static str {
    let reason = hyperidle_storage::reason(&error);
    hyperidle_domain::log::error("server", &reason, serde_json::Value::Null);
    "Workspace unavailable"
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    #[ignore = "requires disposable PostgreSQL"]
    async fn the_database_refuses_a_write_on_a_reading_connection() {
        let (config, tls) = super::parse(&std::env::var("HYPERIDLE_TEST_PG").unwrap()).unwrap();
        let (db, _) = super::connect_reader(&config, &tls, None).await.unwrap();
        let refused = db.batch_execute("CREATE TABLE written(id int)").await;
        assert_eq!(
            refused.unwrap_err().code(),
            Some(&tokio_postgres::error::SqlState::READ_ONLY_SQL_TRANSACTION)
        );
    }
}
