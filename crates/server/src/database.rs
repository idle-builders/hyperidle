//! `DATABASE_URL`, with the old server's choices for TLS.
use native_tls::{Certificate, TlsConnector};
use postgres_native_tls::MakeTlsConnector;
use std::{env, fs, time::Duration};
use tokio_postgres::{Config, config::SslMode};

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
        let parsed = reqwest::Url::parse(url).map_err(|_| "Invalid DATABASE_URL")?;
        for (name, value) in parsed.query_pairs() {
            match &*name {
                "sslmode" => mode = mode.or(Some(value.into_owned())),
                "sslrootcert" => root = root.or(Some(value.into_owned())),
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

/// Why the database could not be reached. Neither the address nor the password is in it.
pub fn unavailable(error: tokio_postgres::Error) -> &'static str {
    let message = match std::error::Error::source(&error) {
        Some(cause) => match cause.downcast_ref::<tokio_postgres::error::DbError>() {
            Some(db) => format!("{error}: {} {}", db.code().code(), db.message()),
            None => format!("{error}: {cause}"),
        },
        None => error.to_string(),
    };
    hyperidle_domain::log::error("server", &message, serde_json::Value::Null);
    "Workspace unavailable"
}
