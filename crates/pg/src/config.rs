//! Where and how to connect. libpq reads the address; nothing is taken from the environment.
use crate::{
    Client, Connection, Error,
    connection::Settings,
    error::Kind,
    ffi::{self, libpq},
};
use std::{
    collections::BTreeMap,
    ffi::{CStr, CString},
    path::{Path, PathBuf},
    str::FromStr,
    time::Duration,
};

/// Callers pass it where the old drivers took their TLS. TLS is chosen in [`Config`].
#[derive(Debug, Clone, Copy)]
pub struct NoTls;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SslMode {
    Disable,
    Prefer,
    Require,
    VerifyCa,
    VerifyFull,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Host {
    Tcp(String),
    Unix(PathBuf),
}

#[derive(Clone, Default)]
pub struct Config {
    options: BTreeMap<String, String>,
    connect_timeout: Option<Duration>,
}

/// The entries of an array libpq returns, which ends with a null keyword.
unsafe fn entries<'a>(
    first: *const ffi::ConninfoOption,
) -> impl Iterator<Item = &'a ffi::ConninfoOption> {
    (0..)
        .map(move |i| unsafe { &*first.add(i) })
        .take_while(|option| !option.keyword.is_null())
}

impl FromStr for Config {
    type Err = Error;

    fn from_str(text: &str) -> Result<Self, Error> {
        let libpq = libpq().map_err(|e| Error::with(Kind::Config, e))?;
        let text = CString::new(text).map_err(|e| Error::with(Kind::Config, e))?;
        let mut message = std::ptr::null_mut();
        let parsed = unsafe { (libpq.PQconninfoParse)(text.as_ptr(), &mut message) };
        if parsed.is_null() {
            // libpq's message can quote the address, password included.
            if !message.is_null() {
                unsafe { (libpq.PQfreemem)(message.cast()) };
            }
            return Err(Error::new(Kind::Config, None));
        }
        let mut config = Config::new();
        for option in unsafe { entries(parsed) } {
            if !option.val.is_null() {
                config.set(&unsafe { ffi::text(option.keyword) }, unsafe {
                    ffi::text(option.val)
                });
            }
        }
        unsafe { (libpq.PQconninfoFree)(parsed) };
        // libpq reads values only when it connects, and its own time limit not at all when it
        // is not allowed to block. Both are read here, as the old driver did.
        let invalid = |_| Error::new(Kind::Config, None);
        for port in config.get("port").into_iter().flat_map(|p| p.split(',')) {
            if !port.is_empty() {
                port.parse::<u16>().map_err(invalid)?;
            }
        }
        if let Some(seconds) = config.options.remove("connect_timeout") {
            let seconds = seconds.parse::<i64>().map_err(invalid)?;
            if seconds > 0 {
                config.connect_timeout = Some(Duration::from_secs(seconds as u64));
            }
        }
        Ok(config)
    }
}

impl Config {
    pub fn new() -> Self {
        Self::default()
    }

    fn set(&mut self, keyword: &str, value: impl Into<String>) -> &mut Self {
        self.options.insert(keyword.into(), value.into());
        self
    }

    fn get(&self, keyword: &str) -> Option<&str> {
        self.options.get(keyword).map(String::as_str)
    }

    pub fn host(&mut self, host: &str) -> &mut Self {
        self.set("host", host)
    }
    pub fn host_path(&mut self, path: impl AsRef<Path>) -> &mut Self {
        self.set("host", path.as_ref().to_string_lossy())
    }
    pub fn port(&mut self, port: u16) -> &mut Self {
        self.set("port", port.to_string())
    }
    pub fn user(&mut self, user: &str) -> &mut Self {
        self.set("user", user)
    }
    pub fn password(&mut self, password: impl AsRef<str>) -> &mut Self {
        self.set("password", password.as_ref())
    }
    pub fn dbname(&mut self, name: &str) -> &mut Self {
        self.set("dbname", name)
    }
    pub fn options(&mut self, options: &str) -> &mut Self {
        self.set("options", options)
    }
    pub fn connect_timeout(&mut self, timeout: Duration) -> &mut Self {
        self.connect_timeout = Some(timeout);
        self
    }
    pub fn ssl_mode(&mut self, mode: SslMode) -> &mut Self {
        let mode = match mode {
            SslMode::Disable => "disable",
            SslMode::Prefer => "prefer",
            SslMode::Require => "require",
            SslMode::VerifyCa => "verify-ca",
            SslMode::VerifyFull => "verify-full",
        };
        self.set("sslmode", mode)
    }

    pub fn get_ssl_mode(&self) -> SslMode {
        match self.get("sslmode") {
            Some("prefer" | "allow") => SslMode::Prefer,
            Some("require") => SslMode::Require,
            Some("verify-ca") => SslMode::VerifyCa,
            Some("verify-full") => SslMode::VerifyFull,
            _ => SslMode::Disable,
        }
    }
    pub fn get_user(&self) -> Option<&str> {
        self.get("user")
    }
    pub fn get_password(&self) -> Option<&[u8]> {
        self.get("password").map(str::as_bytes)
    }
    pub fn get_ports(&self) -> Vec<u16> {
        self.get("port")
            .into_iter()
            .flat_map(|ports| ports.split(','))
            .filter_map(|port| port.parse().ok())
            .collect()
    }
    pub fn get_dbname(&self) -> Option<&str> {
        self.get("dbname")
    }
    pub fn get_hosts(&self) -> Vec<Host> {
        self.get("host")
            .into_iter()
            .flat_map(|hosts| hosts.split(','))
            .filter(|host| !host.is_empty())
            .map(|host| {
                if host.starts_with('/') {
                    Host::Unix(host.into())
                } else {
                    Host::Tcp(host.into())
                }
            })
            .collect()
    }
    pub fn get_hostaddrs(&self) -> Vec<std::net::IpAddr> {
        self.get("hostaddr")
            .into_iter()
            .flat_map(|addresses| addresses.split(','))
            .filter_map(|address| address.parse().ok())
            .collect()
    }

    pub async fn connect(&self, _: NoTls) -> Result<(Client, Connection), Error> {
        let (client, connection, ready) = crate::connection::start(self.settings()?)?;
        ready.await.map_err(|_| Error::closed())??;
        Ok((client, connection))
    }

    /// What libpq is given. A variable such as `PGPORT` must not change where we connect, so
    /// every option that one could fill, and that the address leaves open, gets libpq's default.
    pub(crate) fn settings(&self) -> Result<Settings, Error> {
        if self.get("host").is_none() && self.get("hostaddr").is_none() {
            return Err(Error::with(
                Kind::Config,
                "both host and hostaddr are missing",
            ));
        }
        let libpq = libpq().map_err(|e| Error::with(Kind::Config, e))?;
        let mut options = self.options.clone();
        let defaults = unsafe { (libpq.PQconndefaults)() };
        if defaults.is_null() {
            return Err(Error::with(Kind::Config, "out of memory"));
        }
        for option in unsafe { entries(defaults) } {
            // A service cannot be named as none, so `PGSERVICE` alone is libpq's to read.
            if option.envvar.is_null() || unsafe { ffi::text(option.keyword) } == "service" {
                continue;
            }
            let variable = unsafe { CStr::from_ptr(option.envvar) };
            if std::env::var_os(variable.to_string_lossy().as_ref()).is_some() {
                options
                    .entry(unsafe { ffi::text(option.keyword) })
                    .or_insert_with(|| unsafe { ffi::text(option.compiled) });
            }
        }
        unsafe { (libpq.PQconninfoFree)(defaults) };
        for (keyword, value) in [
            ("sslmode", "disable"),
            ("gssencmode", "disable"),
            // The old drivers never read a password file.
            ("passfile", "/dev/null/none"),
            ("client_encoding", "UTF8"),
        ] {
            options
                .entry(keyword.into())
                .or_insert_with(|| value.into());
        }
        let mut conninfo = String::new();
        for (keyword, value) in &options {
            let value = value.replace('\\', "\\\\").replace('\'', "\\'");
            conninfo.push_str(&format!("{keyword}='{value}' "));
        }
        Ok(Settings {
            conninfo: CString::new(conninfo).map_err(|e| Error::with(Kind::Config, e))?,
            timeout: self.connect_timeout,
        })
    }
}

pub async fn connect(text: &str, tls: NoTls) -> Result<(Client, Connection), Error> {
    text.parse::<Config>()?.connect(tls).await
}
