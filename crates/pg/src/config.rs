//! Where and how to connect. libpq reads the address.
use crate::{
    Client, Connection, Error,
    error::Kind,
    ffi::{self, libpq},
};
use std::{
    collections::BTreeMap,
    ffi::CString,
    path::{Path, PathBuf},
    str::FromStr,
    time::Duration,
};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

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
    pub(crate) connect_timeout: Option<Duration>,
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
        let text = CString::new(text).map_err(|_| Error::new(Kind::Config, None))?;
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
        // is not allowed to block. Both are read here.
        let invalid = |_| Error::new(Kind::Config, None);
        // Only these options: a service file must not supply a different host, nor an unknown
        // TLS mode become plaintext.
        for (key, value) in &config.options {
            match key.as_str() {
                "sslmode" if matches!(value.as_str(), "disable" | "prefer" | "require") => {}
                "user"
                | "password"
                | "dbname"
                | "options"
                | "application_name"
                | "sslnegotiation"
                | "host"
                | "hostaddr"
                | "port"
                | "connect_timeout"
                | "tcp_user_timeout"
                | "keepalives"
                | "keepalives_idle"
                | "keepalives_interval"
                | "target_session_attrs"
                | "channel_binding"
                | "load_balance_hosts" => {}
                _ => return Err(Error::new(Kind::Config, None)),
            }
        }
        for port in config.get("port").into_iter().flat_map(|p| p.split(',')) {
            if !port.is_empty() {
                port.parse::<u16>().map_err(invalid)?;
            }
        }
        // Reject non-standard forms like `0x08080808` that `getaddrinfo` accepts but `IpAddr` drops.
        for address in config
            .get("hostaddr")
            .into_iter()
            .flat_map(|a| a.split(','))
        {
            if !address.is_empty() {
                address
                    .parse::<std::net::IpAddr>()
                    .map_err(|_| Error::new(Kind::Config, None))?;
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

    pub fn host_path(&mut self, path: impl AsRef<Path>) -> &mut Self {
        self.set("host", path.as_ref().to_string_lossy())
    }
    pub fn port(&mut self, port: u16) -> &mut Self {
        self.set("port", port.to_string())
    }
    pub fn user(&mut self, user: &str) -> &mut Self {
        self.set("user", user)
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
    /// The file of authorities the server's certificate is checked against, or `system` for
    /// the computer's own, which only `VerifyFull` takes.
    pub fn ssl_root_cert(&mut self, file: &str) -> &mut Self {
        self.set("sslrootcert", file)
    }

    pub fn get_ssl_mode(&self) -> SslMode {
        match self.get("sslmode") {
            Some("prefer") => SslMode::Prefer,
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

    pub async fn connect(&self) -> Result<(Client, Connection), Error> {
        self.open(None).await
    }

    /// A connection that also hands on the payload of every notification it gets, on the
    /// channels it was told to `LISTEN` to. The receiver ends when the connection does.
    pub async fn connect_listening(
        &self,
    ) -> Result<(Client, Connection, UnboundedReceiver<String>), Error> {
        let (heard, hears) = unbounded_channel();
        let (client, connection) = self.open(Some(heard)).await?;
        Ok((client, connection, hears))
    }

    async fn open(
        &self,
        heard: Option<UnboundedSender<String>>,
    ) -> Result<(Client, Connection), Error> {
        let (send, ready) = tokio::sync::oneshot::channel();
        let start = move |result| {
            let _ = send.send(result);
        };
        let (client, connection) = crate::connection::start(self.settings()?, start, heard)?;
        // PQconnectStart can block in DNS. Time the caller's wait, including that lookup.
        match self.connect_timeout {
            Some(limit) => tokio::time::timeout(limit, ready)
                .await
                .map_err(|_| Error::new(Kind::Timeout, None))?,
            None => ready.await,
        }
        .map_err(|_| Error::closed())??;
        Ok((client, connection))
    }

    /// What libpq is given: the address, and our choice for whatever it leaves open. Without
    /// one libpq would look for passwords, certificates and lists in the person's home folder.
    pub(crate) fn settings(&self) -> Result<CString, Error> {
        if self.get("host").is_none() && self.get("hostaddr").is_none() {
            return Err(Error::with(
                Kind::Config,
                "both host and hostaddr are missing",
            ));
        }
        // libpq ignores sslmode on Unix sockets.
        if matches!(
            self.get_ssl_mode(),
            SslMode::Require | SslMode::VerifyCa | SslMode::VerifyFull
        ) && self.get("host").is_none_or(|hosts| {
            hosts
                .split(',')
                .any(|host| host.is_empty() || host.starts_with(['/', '@']))
        }) {
            return Err(Error::with(Kind::Connect, "TLS requires a TCP host"));
        }
        let mut options = self.options.clone();
        // A path that cannot exist.
        const NONE: &str = "/dev/null/none";
        for (keyword, value) in [
            ("sslmode", "disable"),
            ("sslrootcert", NONE),
            ("sslcrl", NONE),
            ("gssencmode", "disable"),
            ("passfile", NONE),
            ("client_encoding", "UTF8"),
            // A server that is gone without a word is noticed within a minute.
            ("keepalives_idle", "30"),
            ("keepalives_interval", "10"),
            ("keepalives_count", "3"),
            ("tcp_user_timeout", "60000"),
        ] {
            options
                .entry(keyword.into())
                .or_insert_with(|| value.into());
        }
        // No client certificate, ever.
        options.insert("sslcertmode".into(), "disable".into());
        let mut conninfo = String::new();
        for (keyword, value) in &options {
            let value = value.replace('\\', "\\\\").replace('\'', "\\'");
            conninfo.push_str(&format!("{keyword}='{value}' "));
        }
        CString::new(conninfo).map_err(|_| Error::new(Kind::Config, None))
    }
}

pub async fn connect(text: &str) -> Result<(Client, Connection), Error> {
    text.parse::<Config>()?.connect().await
}

/// Takes every variable libpq reads out of this process, so that none changes where or how we
/// connect.
///
/// # Safety
/// Call before the program has a second thread.
pub unsafe fn forget_environment() {
    for (name, _) in std::env::vars_os() {
        if name.as_encoded_bytes().starts_with(b"PG") {
            unsafe { std::env::remove_var(name) };
        }
    }
}

/// Loads libpq now, to say why it cannot be, before an address is read.
pub fn load() -> Result<(), String> {
    libpq().map(drop)
}

/// Whether this libpq was built to encrypt. The one in the Mac app was not.
pub fn encrypts() -> bool {
    libpq().is_ok_and(|libpq| {
        let none = std::ptr::null_mut();
        !unsafe { (libpq.PQsslAttribute)(none, c"library".as_ptr()) }.is_null()
    })
}
