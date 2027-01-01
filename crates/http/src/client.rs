//! A client: HTTP/1.1 on Tokio, TLS by the system. Dropping what it returns closes the
//! connection. Nothing follows redirects, and nothing is sent twice.
use crate::{
    Address, Answer, Decoder, Framing, answer_head,
    dial::dial,
    proxy::{Proxies, Proxy},
};
use std::{
    fmt::Write,
    future::{Future, poll_fn},
    io,
    pin::Pin,
    sync::{Arc, Mutex},
    task::Poll,
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf},
    time::Instant,
};

/// The least room for one read.
const READ: usize = 16 * 1024;
/// The most connections kept for reuse.
const KEPT: usize = 10;
/// The most `1xx` heads before the answer: a server could send them for ever.
const MAX_INFO: usize = 16;

#[derive(Debug)]
pub enum Error {
    /// Not an address or a request that can be sent.
    Request,
    Connect(io::Error),
    Tls(String),
    Timeout,
    /// The connection broke, or closed before the answer was complete.
    Broken(io::Error),
    /// The answer is not HTTP as read here.
    Answer,
    /// A WebSocket was asked for and this came instead.
    Refused(u16),
    TooLarge,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Request => f.write_str("the request cannot be sent"),
            Self::Connect(e) => write!(f, "could not connect: {e}"),
            Self::Tls(e) => write!(f, "TLS failed: {e}"),
            Self::Timeout => f.write_str("the request took too long"),
            Self::Broken(e) => write!(f, "the connection broke: {e}"),
            Self::Answer => f.write_str("the answer is not valid HTTP"),
            Self::Refused(status) => write!(f, "the server answered {status}"),
            Self::TooLarge => f.write_str("the answer is too large"),
        }
    }
}

impl std::error::Error for Error {}

/// Not printable: it carries keys.
#[derive(Clone)]
pub struct Request {
    pub method: &'static str,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// Instead of the client's.
    pub timeout: Option<Duration>,
}

impl Request {
    pub fn new(method: &'static str, url: impl Into<String>) -> Self {
        Self {
            method,
            url: url.into(),
            headers: Vec::new(),
            body: Vec::new(),
            timeout: None,
        }
    }

    pub fn get(url: impl Into<String>) -> Self {
        Self::new("GET", url)
    }

    pub fn post(url: impl Into<String>) -> Self {
        Self::new("POST", url)
    }

    /// A call to our own server: `{base}/api/{path}` as the holder of `key`, with a JSON body.
    pub fn action(
        base: impl std::fmt::Display,
        path: &str,
        key: &str,
        body: impl std::fmt::Display,
    ) -> Self {
        Self::post(format!("{base}/api/{path}"))
            .header("X-API-Key", key)
            .json(body)
    }

    pub fn header(mut self, name: &str, value: impl Into<String>) -> Self {
        self.headers.push((name.to_owned(), value.into()));
        self
    }

    pub fn body(mut self, body: impl Into<Vec<u8>>) -> Self {
        self.body = body.into();
        self
    }

    /// A body and what it is.
    pub fn content(self, kind: &str, body: impl Into<Vec<u8>>) -> Self {
        self.header("content-type", kind).body(body)
    }

    pub fn json(self, body: impl std::fmt::Display) -> Self {
        self.content("application/json", body.to_string())
    }

    pub fn timeout(mut self, limit: Duration) -> Self {
        self.timeout = Some(limit);
        self
    }
}

#[derive(Default)]
pub struct Config {
    /// For a whole exchange, the body included.
    pub timeout: Option<Duration>,
    /// For reaching the server, TLS included.
    pub connect_timeout: Option<Duration>,
    /// How long a connection waits for its next request. Without it, each has its own.
    pub keep: Option<Duration>,
    /// Go through the proxies the environment names.
    pub env_proxy: bool,
    /// Instead of the system's authorities.
    pub tls: Option<native_tls::TlsConnector>,
}

pub trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}
/// A connection, encrypted or not.
pub type Stream = Box<dyn Io>;

struct Idle {
    /// The scheme, host and port the connection leads to.
    key: String,
    since: Instant,
    stream: Stream,
}

type Pool = Arc<Mutex<Vec<Idle>>>;

#[derive(Clone, Default)]
pub struct Client {
    config: Arc<Config>,
    proxies: Arc<Proxies>,
    pool: Pool,
}

impl Client {
    pub fn new(config: Config) -> Self {
        let proxies = if config.env_proxy {
            Proxies::from_env()
        } else {
            Proxies::default()
        };
        Self {
            config: Arc::new(config),
            proxies: Arc::new(proxies),
            pool: Pool::default(),
        }
    }

    /// The answer's head; the body is read from what is returned.
    pub async fn send(&self, request: &Request) -> Result<Response, Error> {
        let limit = request.timeout.or(self.config.timeout);
        let deadline = limit.and_then(|limit| Instant::now().checked_add(limit));
        until(deadline, self.exchange(request, deadline)).await
    }

    async fn exchange(
        &self,
        request: &Request,
        deadline: Option<Instant>,
    ) -> Result<Response, Error> {
        let address = Address::parse(&request.url)
            .filter(|address| !address.credentials)
            .ok_or(Error::Request)?;
        let proxy = self.proxies.of(&address);
        // A plain request is handed to a proxy whole; a secure one goes through a tunnel.
        let forwarded = proxy.filter(|_| !address.secure);
        let message = self.message(request, &address, forwarded)?;
        let key = format!("{}://{}", address.scheme(), address.host_port());
        let mut stream = match self.kept(&key).await {
            Some(stream) => stream,
            None => {
                let limit = self.config.connect_timeout;
                let deadline = limit.and_then(|limit| Instant::now().checked_add(limit));
                until(deadline, self.connect(&address, proxy)).await?
            }
        };
        let (head, buf, sent) = converse(&mut stream, &message).await?;
        let framing = head.framing(request.method).map_err(|_| Error::Answer)?;
        let keep = self.config.keep.is_some()
            && sent
            && head.status != 101
            && head.headers.keep_alive(head.http11)
            && framing.is_some()
            // A caller that names one means something else than our keeping it.
            && !request.headers.iter().any(|(name, _)| name.eq_ignore_ascii_case("connection"));
        let mut response = Response {
            body: framing.map(Decoder::new),
            length: match framing {
                Some(Framing::Length(length)) => Some(length),
                _ => None,
            },
            head,
            stream: Some(stream),
            buf,
            deadline,
            keep: keep.then(|| (self.pool.clone(), key)),
        };
        response.finish();
        Ok(response)
    }

    /// The request as bytes.
    fn message(
        &self,
        request: &Request,
        address: &Address,
        proxy: Option<&Proxy>,
    ) -> Result<Vec<u8>, Error> {
        let mut head = format!("{} ", request.method);
        if proxy.is_some() {
            let _ = write!(head, "{}://{}", address.scheme(), address.host_port());
        }
        let _ = write!(head, "{} HTTP/1.1\r\n", address.target());
        let _ = write!(head, "host: {}\r\n", address.host_port());
        let (mut accept, mut connection) = (false, false);
        for (name, value) in &request.headers {
            let token = |b: u8| b.is_ascii_alphanumeric() || b"-_.!#$%&'*+^`|~".contains(&b);
            if name.is_empty()
                || !name.bytes().all(token)
                || value.bytes().any(|b| b.is_ascii_control() && b != b'\t')
            {
                return Err(Error::Request);
            }
            accept |= name.eq_ignore_ascii_case("accept");
            connection |= name.eq_ignore_ascii_case("connection");
            let _ = write!(head, "{name}: {value}\r\n");
        }
        if !accept {
            head.push_str("accept: */*\r\n");
        }
        if let Some(auth) = proxy.and_then(|proxy| proxy.auth.as_deref()) {
            let _ = write!(head, "proxy-authorization: {auth}\r\n");
        }
        if self.config.keep.is_none() && !connection {
            head.push_str("connection: close\r\n");
        }
        if !request.body.is_empty() || matches!(request.method, "POST" | "PUT" | "PATCH") {
            let _ = write!(head, "content-length: {}\r\n", request.body.len());
        }
        head.push_str("\r\n");
        let mut message = head.into_bytes();
        message.extend_from_slice(&request.body);
        Ok(message)
    }

    /// A kept connection to `key` that the server has not closed or written to.
    async fn kept(&self, key: &str) -> Option<Stream> {
        let age = self.config.keep?;
        loop {
            let mut idle = {
                let mut pool = self.pool.lock().unwrap();
                pool.retain(|idle| idle.since.elapsed() < age);
                let at = pool.iter().rposition(|idle| idle.key == key)?;
                pool.remove(at)
            };
            // Lets the runtime see what has arrived since it was put back.
            tokio::task::yield_now().await;
            let quiet = poll_fn(|cx| {
                let mut byte = [0];
                let mut byte = ReadBuf::new(&mut byte);
                Poll::Ready(
                    Pin::new(&mut idle.stream)
                        .poll_read(cx, &mut byte)
                        .is_pending(),
                )
            })
            .await;
            if quiet {
                return Some(idle.stream);
            }
        }
    }

    async fn connect(&self, address: &Address, proxy: Option<&Proxy>) -> Result<Stream, Error> {
        let Some(proxy) = proxy else {
            let tcp = dial(address.bare_host(), address.port_or_default()).await?;
            return if address.secure {
                self.encrypt(address.bare_host(), tcp).await
            } else {
                Ok(Box::new(tcp))
            };
        };
        let tcp = dial(proxy.address.bare_host(), proxy.address.port_or_default()).await?;
        let mut stream: Stream = if proxy.address.secure {
            self.encrypt(proxy.address.bare_host(), tcp).await?
        } else {
            Box::new(tcp)
        };
        if !address.secure {
            return Ok(stream);
        }
        let target = format!("{}:{}", address.host, address.port_or_default());
        let mut connect = format!("CONNECT {target} HTTP/1.1\r\nhost: {target}\r\n");
        if let Some(auth) = &proxy.auth {
            let _ = write!(connect, "proxy-authorization: {auth}\r\n");
        }
        connect.push_str("\r\n");
        let (head, early, _) = converse(&mut stream, connect.as_bytes()).await?;
        if !(200..300).contains(&head.status) || !early.is_empty() {
            let why = format!("the proxy answered {}", head.status);
            return Err(Error::Connect(io::Error::other(why)));
        }
        self.encrypt(address.bare_host(), stream).await
    }

    async fn encrypt(&self, host: &str, stream: impl Io + 'static) -> Result<Stream, Error> {
        let connector = match &self.config.tls {
            Some(connector) => connector.clone(),
            None => native_tls::TlsConnector::new().map_err(|e| Error::Tls(e.to_string()))?,
        };
        let stream = tokio_native_tls::TlsConnector::from(connector)
            .connect(host, stream)
            .await
            .map_err(|e| Error::Tls(e.to_string()))?;
        Ok(Box::new(stream))
    }
}

async fn until<T>(
    deadline: Option<Instant>,
    work: impl Future<Output = Result<T, Error>>,
) -> Result<T, Error> {
    match deadline {
        Some(deadline) => tokio::time::timeout_at(deadline, work)
            .await
            .unwrap_or(Err(Error::Timeout)),
        None => work.await,
    }
}

/// Writes `message` while reading the answer, which may come before all of it is sent. Gives
/// the head, what was read past it, and whether all of `message` was sent.
async fn converse(stream: &mut Stream, message: &[u8]) -> Result<(Answer, Vec<u8>, bool), Error> {
    let (mut from, mut to) = tokio::io::split(stream);
    let write = async {
        to.write_all(message).await?;
        to.flush().await
    };
    let read = async {
        let mut buf = Vec::new();
        let mut seen = 0usize;
        let mut info = 0usize;
        loop {
            // Parsing again after each of a long head's many pieces would cost its square.
            let ended = buf[seen.saturating_sub(3)..]
                .windows(2)
                .any(|w| w == b"\n\n" || w == b"\n\r");
            seen = buf.len();
            if seen > 0 && (seen < 4096 || ended || seen >= crate::MAX_HEAD) {
                match answer_head(&buf).map_err(|_| Error::Answer)? {
                    Some((head, length)) => {
                        buf.drain(..length);
                        seen = 0;
                        // `100 Continue` and its like come before the answer.
                        if head.status >= 200 || head.status == 101 {
                            return Ok((head, buf));
                        }
                        info += 1;
                        if info >= MAX_INFO {
                            return Err(Error::Answer);
                        }
                        continue;
                    }
                    None => {}
                }
            }
            buf.reserve(READ);
            match from.read_buf(&mut buf).await {
                Ok(0) => return Err(Error::Broken(io::ErrorKind::UnexpectedEof.into())),
                Ok(_) => {}
                Err(e) => return Err(Error::Broken(e)),
            }
        }
    };
    tokio::pin!(write, read);
    let mut sent = None;
    let (head, buf) = loop {
        tokio::select! {
            biased;
            result = &mut write, if sent.is_none() => sent = Some(result),
            // A server that refuses an upload answers and closes: its answer is still read.
            found = &mut read => match found {
                Ok(found) => break found,
                Err(e) => return Err(match sent.take() {
                    Some(Err(write)) => Error::Broken(write),
                    _ => e,
                }),
            },
        }
    };
    Ok((head, buf, matches!(sent, Some(Ok(())))))
}

pub struct Response {
    head: Answer,
    /// `None` once the body is read and the connection given back.
    stream: Option<Stream>,
    /// Read from the stream, not yet used.
    buf: Vec<u8>,
    /// `None` when only closing the connection ends it.
    body: Option<Decoder>,
    length: Option<u64>,
    deadline: Option<Instant>,
    keep: Option<(Pool, String)>,
}

impl Response {
    pub fn status(&self) -> u16 {
        self.head.status
    }

    pub fn reason(&self) -> &str {
        &self.head.reason
    }

    pub fn head(&self) -> &Answer {
        &self.head
    }

    fn done(&self) -> bool {
        self.body.as_ref().is_some_and(Decoder::done)
    }

    /// Gives the connection back once its body is read.
    fn finish(&mut self) {
        if !self.done() || self.head.status == 101 {
            return;
        }
        let (Some(stream), Some((pool, key))) = (self.stream.take(), self.keep.take()) else {
            return;
        };
        // More than the answer was sent: the connection is not where a next one begins.
        if !self.buf.is_empty() {
            return;
        }
        let mut pool = pool.lock().unwrap();
        if pool.len() >= KEPT {
            pool.remove(0);
        }
        pool.push(Idle {
            key,
            since: Instant::now(),
            stream,
        });
    }

    /// The next piece of the body; `None` once it is complete.
    pub async fn chunk(&mut self) -> Result<Option<Vec<u8>>, Error> {
        let mut data = Vec::new();
        let more = self.append(&mut data, usize::MAX).await?;
        Ok(more.then_some(data))
    }

    /// Appends the next piece of the body to `data`, which may not grow past `limit`; `false`
    /// once the body is complete.
    async fn append(&mut self, data: &mut Vec<u8>, limit: usize) -> Result<bool, Error> {
        let before = data.len();
        let add = |data: &mut Vec<u8>, piece: &[u8]| {
            if piece.len() > limit - data.len() {
                return Err(Error::TooLarge);
            }
            data.extend_from_slice(piece);
            Ok(())
        };
        loop {
            match &mut self.body {
                Some(decoder) => {
                    let mut used = 0;
                    loop {
                        let (step, piece) = decoder
                            .decode(&self.buf[used..])
                            .map_err(|_| Error::Answer)?;
                        if step == 0 {
                            break;
                        }
                        used += step;
                        add(data, piece)?;
                    }
                    self.buf.drain(..used);
                }
                None => {
                    add(data, &self.buf)?;
                    self.buf.clear();
                }
            }
            self.finish();
            if data.len() > before {
                return Ok(true);
            }
            if self.done() {
                return Ok(false);
            }
            let Some(stream) = &mut self.stream else {
                return Ok(false);
            };
            self.buf.reserve(READ);
            let read = async { stream.read_buf(&mut self.buf).await.map_err(Error::Broken) };
            if until(self.deadline, read).await? == 0 {
                if self.body.is_some() {
                    return Err(Error::Broken(io::ErrorKind::UnexpectedEof.into()));
                }
                self.stream = None;
                return Ok(false);
            }
        }
    }

    /// The whole body, if it is at most `limit` bytes.
    pub async fn bytes(mut self, limit: usize) -> Result<Vec<u8>, Error> {
        if self.length.is_some_and(|length| length > limit as u64) {
            return Err(Error::TooLarge);
        }
        let mut body = Vec::new();
        while self.append(&mut body, limit).await? {}
        Ok(body)
    }

    /// The connection, after `101`, and what was already read from it.
    pub fn upgrade(self) -> Option<(Stream, Vec<u8>)> {
        let stream = self.stream.filter(|_| self.head.status == 101)?;
        Some((stream, self.buf))
    }
}

#[cfg(test)]
mod tests;
