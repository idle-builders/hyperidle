//! A server: one task for each connection, one request at a time on it.
use crate::message::{Decoder, Head, MAX_HEAD, request_head, response_head};
use std::{
    collections::HashMap,
    fmt,
    future::Future,
    hash::Hash,
    net::{IpAddr, Ipv6Addr},
    pin::Pin,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::watch,
};

/// How long a head may take from its first byte to its last. A connection that waits for its
/// next request is timed only by `Limits::idle`.
const HEAD_TIME: Duration = Duration::from_secs(30);

/// How long the other side may neither send nor take a byte before the connection is dropped. Tests wait for real: a paused clock runs ahead of a socket.
pub(crate) const IO_TIME: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 30 });

/// Extra time a request on its way and a response get once the server has been asked to stop.
const STOP_IO_TIME: Duration = Duration::from_secs(1);

/// The least room for one read.
const READ: usize = 4096;

/// What a handler returns: `|request| Box::pin(route(request))`.
pub type Handled<'a> = Pin<Box<dyn Future<Output = Response> + Send + 'a>>;

/// What a server that strangers can reach holds at most.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Open connections in all, and from one address. One too many is closed unanswered.
    pub connections: usize,
    pub per_address: usize,
    /// How long a connection may wait for a request.
    pub idle: Option<Duration>,
}

impl Limits {
    pub const NONE: Self = Self {
        connections: usize::MAX,
        per_address: usize::MAX,
        idle: None,
    };
}

/// Places in use, in all and for each holder.
pub struct Places<K: Eq + Hash> {
    all: usize,
    each: usize,
    held: Arc<Mutex<Held<K>>>,
}

#[derive(Debug)]
struct Held<K> {
    all: usize,
    each: HashMap<K, usize>,
}

/// One place, free again when this is dropped.
pub struct Place<K: Eq + Hash> {
    key: K,
    held: Arc<Mutex<Held<K>>>,
}

impl<K: Clone + Eq + Hash> Places<K> {
    pub fn new(all: usize, each: usize) -> Self {
        Self {
            all,
            each,
            held: Arc::new(Mutex::new(Held {
                all: 0,
                each: HashMap::new(),
            })),
        }
    }

    pub fn take(&self, key: K) -> Option<Place<K>> {
        let mut held = self.held.lock().unwrap_or_else(|e| e.into_inner());
        if held.all >= self.all || held.each.get(&key).copied().unwrap_or(0) >= self.each {
            return None;
        }
        held.all += 1;
        *held.each.entry(key.clone()).or_default() += 1;
        Some(Place {
            key,
            held: self.held.clone(),
        })
    }
}

impl<K: Eq + Hash> Drop for Place<K> {
    fn drop(&mut self) {
        let mut held = self.held.lock().unwrap_or_else(|e| e.into_inner());
        held.all -= 1;
        if let Some(count) = held.each.get_mut(&self.key) {
            *count -= 1;
            if *count == 0 {
                held.each.remove(&self.key);
            }
        }
    }
}

/// The rest of a connection that speaks another protocol after its `101`.
type Switch =
    Box<dyn FnOnce(TcpStream, Vec<u8>) -> Pin<Box<dyn Future<Output = ()> + Send>> + Send>;

#[derive(Default)]
pub struct Response {
    pub status: u16,
    /// Without `content-length`, `connection` and `date`, which the server writes.
    pub fields: Vec<(&'static str, String)>,
    pub body: Vec<u8>,
    switch: Option<(String, Switch)>,
}

impl fmt::Debug for Response {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Response")
            .field("status", &self.status)
            .field("fields", &self.fields)
            .field("body", &self.body.len())
            .finish()
    }
}

impl Response {
    pub fn new(status: u16) -> Self {
        Self {
            status,
            ..Self::default()
        }
    }

    /// Writes `answer`, the whole `101` head, and hands the connection and what was already
    /// read from it to `run`, which is dropped when the server stops.
    pub fn switch<F>(
        answer: String,
        run: impl FnOnce(TcpStream, Vec<u8>) -> F + Send + 'static,
    ) -> Self
    where
        F: Future<Output = ()> + Send + 'static,
    {
        let mut response = Self::new(101);
        let run: Switch = Box::new(move |stream, early| Box::pin(run(stream, early)));
        response.switch = Some((answer, run));
        response
    }

    pub fn with(mut self, name: &'static str, value: &str) -> Self {
        self.fields.push((name, value.to_owned()));
        self
    }

    pub fn body(mut self, content_type: &str, body: impl Into<Vec<u8>>) -> Self {
        self.body = body.into();
        self.with("content-type", content_type)
    }

    pub fn text(status: u16, text: impl Into<String>) -> Self {
        Self::new(status).body("text/plain; charset=utf-8", text.into())
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum BodyError {
    TooLarge,
    /// It ended early or is not framed as its head says.
    Broken,
}

/// The address that counts: of IPv6 the network, as one line has a whole `/64` to choose from.
pub fn address_bucket(ip: IpAddr) -> IpAddr {
    match ip.to_canonical() {
        IpAddr::V4(v4) => IpAddr::V4(v4),
        IpAddr::V6(v6) => {
            let [a, b, c, d, ..] = v6.segments();
            IpAddr::V6(Ipv6Addr::new(a, b, c, d, 0, 0, 0, 0))
        }
    }
}

/// A request and the connection it came on. Its body is read only when asked for.
pub struct Request {
    pub head: Head,
    pub peer: IpAddr,
    stream: TcpStream,
    /// Read from the stream, not yet used.
    buf: Vec<u8>,
    body: Decoder,
    /// The client waits to be told to send its body.
    expects_continue: bool,
    stop: watch::Receiver<()>,
}

/// The head only: the bytes read may hold secrets.
impl fmt::Debug for Request {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Request").field("head", &self.head).finish()
    }
}

impl Request {
    /// Wait for EOF without consuming a body or the next request. If there is more
    /// input, leave it alone and let the handler finish.
    pub async fn disconnected(&self) {
        if !self.buf.is_empty() || matches!(self.stream.peek(&mut [0]).await, Ok(1..)) {
            std::future::pending().await
        }
    }

    /// The whole body, if it is at most `limit` bytes. It can be read once.
    pub async fn body(&mut self, limit: usize) -> Result<Vec<u8>, BodyError> {
        if self
            .body
            .remaining_length()
            .is_some_and(|left| left > limit as u64)
        {
            return Err(BodyError::TooLarge);
        }
        if std::mem::take(&mut self.expects_continue) && !self.body.done() {
            if !write(
                &mut self.stream,
                b"HTTP/1.1 100 Continue\r\n\r\n",
                &self.stop,
            )
            .await
            {
                return Err(BodyError::Broken);
            }
        }
        let started = tokio::time::Instant::now();
        let stopped = async {
            let _ = self.stop.changed().await;
            tokio::time::sleep(STOP_IO_TIME).await;
        };
        tokio::pin!(stopped);
        let mut body = Vec::new();
        loop {
            let (mut used, mut failed) = (0, None);
            while failed.is_none() {
                match self.body.decode(&self.buf[used..]) {
                    Ok((0, _)) => break,
                    Ok((step, data)) => {
                        // Counted as used also when it is refused: the decoder has passed it,
                        // and body bytes must never be read as a next request.
                        used += step;
                        if data.len() > limit - body.len() {
                            failed = Some(BodyError::TooLarge);
                        } else {
                            body.extend_from_slice(data);
                        }
                    }
                    Err(_) => failed = Some(BodyError::Broken),
                }
            }
            self.buf.drain(..used);
            if let Some(failed) = failed {
                return Err(failed);
            }
            if self
                .body
                .remaining_length()
                .is_some_and(|left| left > (limit - body.len()) as u64)
            {
                return Err(BodyError::TooLarge);
            }
            if self.body.done() {
                return Ok(body);
            }
            // Never idle for IO_TIME, and after that long at least 1,000 bytes a second in all.
            let deadline = started + IO_TIME + Duration::from_millis(body.len() as u64);
            let wait = deadline
                .saturating_duration_since(tokio::time::Instant::now())
                .min(IO_TIME);
            if wait.is_zero() {
                return Err(BodyError::Broken);
            }
            // A body comes in larger pieces than a head.
            self.buf.reserve(8 * READ);
            tokio::select! {
                _ = &mut stopped => return Err(BodyError::Broken),
                got = tokio::time::timeout(wait, read(&mut self.stream, &mut self.buf)) => {
                    if !matches!(got, Ok(Ok(1..))) {
                        return Err(BodyError::Broken);
                    }
                }
            }
        }
    }

    /// Passes over a body nobody read, as far as it has arrived.
    fn skip_body(&mut self) -> bool {
        let mut used = 0;
        while let Ok((step @ 1.., _)) = self.body.decode(&self.buf[used..]) {
            used += step;
        }
        self.buf.drain(..used);
        self.body.done()
    }

    /// The next request's head. `None` when the connection is over, after answering what was not
    /// a request.
    async fn read_head(
        &mut self,
        idle: Option<Duration>,
        stop: &watch::Receiver<()>,
    ) -> Option<Head> {
        let first = idle.filter(|_| self.buf.is_empty()).unwrap_or(HEAD_TIME);
        let deadline = tokio::time::sleep(first);
        tokio::pin!(deadline);
        let mut seen = 0;
        loop {
            // Once per line, of which there are few, and not per read: a head may trickle in.
            let new_line = self.buf[seen..].contains(&b'\n');
            seen = self.buf.len();
            if new_line || seen >= MAX_HEAD {
                let found = request_head(&self.buf).and_then(|found| {
                    found
                        .map(|(head, length)| head.framing().map(|f| (head, length, f)))
                        .transpose()
                });
                match found {
                    Ok(Some((head, length, framing))) => {
                        self.buf.drain(..length);
                        self.body = Decoder::new(framing);
                        return Some(head);
                    }
                    Ok(None) => {}
                    Err(bad) => {
                        self.send(Response::new(bad as u16), true, false, false, stop)
                            .await;
                        return None;
                    }
                }
            }
            tokio::select! {
                got = read(&mut self.stream, &mut self.buf) => {
                    if !matches!(got, Ok(1..)) {
                        return None;
                    }
                }
                _ = &mut deadline, if seen > 0 || idle.is_some() => return None,
            }
            if seen == 0 {
                deadline
                    .as_mut()
                    .reset(tokio::time::Instant::now() + HEAD_TIME);
            }
        }
    }

    /// Whether the response was written whole.
    async fn send(
        &mut self,
        response: Response,
        http11: bool,
        keep: bool,
        head_only: bool,
        stop: &watch::Receiver<()>,
    ) -> bool {
        let mut out = response_head(
            response.status,
            http11,
            &response.fields,
            response.body.len(),
            keep,
        )
        .into_bytes();
        let no_body = head_only
            || (100..200).contains(&response.status)
            || matches!(response.status, 204 | 304);
        if !no_body {
            out.extend_from_slice(&response.body);
        }
        write(&mut self.stream, &out, stop).await
    }
}

/// Writes all of `out` for as long as the client keeps taking it at least at 1,000 bytes/s.
async fn write<S: AsyncWrite + Unpin>(
    stream: &mut S,
    mut out: &[u8],
    stop: &watch::Receiver<()>,
) -> bool {
    let started = tokio::time::Instant::now();
    let mut written = 0usize;
    let all = async {
        while !out.is_empty() {
            let deadline = started + IO_TIME + Duration::from_millis(written as u64);
            let wait = deadline
                .saturating_duration_since(tokio::time::Instant::now())
                .min(IO_TIME);
            if wait.is_zero() {
                return false;
            }
            match tokio::time::timeout(wait, stream.write(out)).await {
                Ok(Ok(taken @ 1..)) => {
                    written += taken;
                    out = &out[taken..];
                }
                _ => return false,
            }
        }
        true
    };
    let mut stop = stop.clone();
    let stopped = async {
        let _ = stop.changed().await;
        tokio::time::sleep(STOP_IO_TIME).await;
    };
    tokio::select! {
        biased;
        whole = all => whole,
        () = stopped => false,
    }
}

/// Appends what has arrived. Safe to drop while it waits: nothing is lost.
async fn read(stream: &mut TcpStream, buf: &mut Vec<u8>) -> std::io::Result<usize> {
    buf.reserve(READ);
    stream.read_buf(buf).await
}

/// Serves `listener` until `stop` ends or this future is dropped. Existing connections
/// get a moment to send a final request. Only `stop` waits for the answers.
pub async fn serve<H>(listener: TcpListener, stop: impl Future<Output = ()>, handler: H)
where
    H: for<'a> Fn(&'a mut Request) -> Handled<'a> + Send + Sync + 'static,
{
    serve_limited(listener, Limits::NONE, stop, handler).await;
}

/// `serve`, holding no more than `limits` allow.
pub async fn serve_limited<H>(
    listener: TcpListener,
    limits: Limits,
    stop: impl Future<Output = ()>,
    handler: H,
) where
    H: for<'a> Fn(&'a mut Request) -> Handled<'a> + Send + Sync + 'static,
{
    let places = Places::<IpAddr>::new(limits.connections, limits.per_address);
    let handler = Arc::new(handler);
    // Every connection holds a receiver: sending, or dropping the sender, tells them to end.
    let (alive, _) = watch::channel(());
    tokio::pin!(stop);
    loop {
        let accepted = tokio::select! {
            biased;
            _ = &mut stop => break,
            accepted = listener.accept() => accepted,
        };
        match accepted {
            Ok((stream, from)) => {
                let peer = from.ip().to_canonical();
                if let Some(place) = places.take(address_bucket(peer)) {
                    let (stop, handler) = (alive.subscribe(), handler.clone());
                    let idle = limits.idle;
                    tokio::spawn(async move {
                        connection(stream, peer, stop, handler, idle).await;
                        drop(place);
                    });
                }
            }
            // Out of file descriptors, or a connection that was gone before it was taken.
            Err(error) if error.kind() != std::io::ErrorKind::ConnectionAborted => {
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
            Err(_) => {}
        }
    }
    drop(listener);
    alive.send_replace(());
    alive.closed().await;
}

async fn connection<H>(
    stream: TcpStream,
    peer: IpAddr,
    stop: watch::Receiver<()>,
    handler: Arc<H>,
    idle: Option<Duration>,
) where
    H: for<'a> Fn(&'a mut Request) -> Handled<'a> + Send + Sync + 'static,
{
    let mut request = Request {
        head: Head::default(),
        peer,
        stream,
        buf: Vec::new(),
        body: Decoder::new(crate::message::Framing::Length(0)),
        expects_continue: false,
        stop: stop.clone(),
    };
    // Waited for once per connection, not anew for every request, which all would queue for.
    let mut waiting = stop.clone();
    let stopped = waiting.changed();
    // A client that keeps its connection may be sending just now: it is answered, and told then
    // that the connection ends.
    let mut last = stop.clone();
    let late = async {
        let _ = last.changed().await;
        tokio::time::sleep(STOP_IO_TIME).await;
    };
    tokio::pin!(stopped, late);
    loop {
        let head = tokio::select! {
            biased;
            _ = &mut late => return,
            head = request.read_head(idle, &stop) => head,
        };
        let Some(head) = head else {
            break;
        };
        let (http11, head_only) = (head.http11, head.method == "HEAD");
        let keep = head.headers.keep_alive(head.http11);
        request.expects_continue = http11 && head.headers.has("expect", "100-continue");
        request.head = head;
        let mut response = handler(&mut request).await;
        let stopping = stop.has_changed().unwrap_or(true);
        if stopping && response.switch.is_some() {
            // A 101 would promise a protocol handler that the stop immediately cancels.
            response = Response::new(503);
        }
        if let Some((answer, run)) = response.switch.take() {
            if write(&mut request.stream, answer.as_bytes(), &stop).await {
                let early = std::mem::take(&mut request.buf);
                tokio::select! {
                    biased;
                    _ = &mut stopped => {}
                    () = run(request.stream, early) => {}
                }
            }
            return;
        }
        // Neither a body that nobody read and is still on its way, nor a stop, is waited for.
        let again = keep && request.skip_body() && !stopping;
        if !request
            .send(response, http11, again, head_only, &stop)
            .await
        {
            return;
        }
        if !again {
            break;
        }
        // An idle connection keeps neither the last head nor a large read buffer.
        request.head = Head::default();
        request.buf.shrink_to(READ);
    }
    // Closing with an upload still arriving can reset the connection before the client
    // sees the answer. End our half first, then give the client time to stop sending.
    if request.stream.shutdown().await.is_ok() && !request.body.done() {
        let mut sink = tokio::io::sink();
        tokio::select! {
            _ = &mut stopped => {}
            _ = tokio::time::sleep(Duration::from_secs(1)) => {}
            _ = tokio::io::copy(&mut request.stream, &mut sink) => {}
        }
    }
}

#[cfg(test)]
mod tests;
