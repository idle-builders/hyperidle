//! A server: one task for each connection, one request at a time on it.
use crate::message::{Decoder, Head, MAX_HEAD, request_head, response_head};
use std::{future::Future, pin::Pin, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::watch,
};

/// How long a head may take from its first byte to its last. A connection that waits for its
/// next request is not timed.
const HEAD_TIME: Duration = Duration::from_secs(30);

/// How long the other side may neither send nor take a byte before the connection is dropped. Tests wait for real: a paused clock runs ahead of a socket.
const IO_TIME: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 30 });

/// Extra time an in-flight response write gets once the server has been asked to stop.
const STOP_WRITE_TIME: Duration = Duration::from_secs(1);

/// The least room for one read.
const READ: usize = 4096;

/// What a handler returns: `|request| Box::pin(route(request))`.
pub type Handled<'a> = Pin<Box<dyn Future<Output = Response> + Send + 'a>>;

#[derive(Debug, Default)]
pub struct Response {
    pub status: u16,
    /// Without `content-length`, `connection` and `date`, which the server writes.
    pub fields: Vec<(&'static str, String)>,
    pub body: Vec<u8>,
}

impl Response {
    pub fn new(status: u16) -> Self {
        Self {
            status,
            ..Self::default()
        }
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

/// A request and the connection it came on. Its body is read only when asked for.
#[derive(Debug)]
pub struct Request {
    pub head: Head,
    stream: TcpStream,
    /// Read from the stream, not yet used.
    buf: Vec<u8>,
    body: Decoder,
    /// The client waits to be told to send its body.
    expects_continue: bool,
}

impl Request {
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
            let go_on = self.stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n");
            if !matches!(tokio::time::timeout(IO_TIME, go_on).await, Ok(Ok(()))) {
                return Err(BodyError::Broken);
            }
        }
        let started = tokio::time::Instant::now();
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
            if !matches!(
                tokio::time::timeout(wait, read(&mut self.stream, &mut self.buf)).await,
                Ok(Ok(1..))
            ) {
                return Err(BodyError::Broken);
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
    async fn read_head(&mut self, stop: &watch::Receiver<()>) -> Option<Head> {
        let deadline = tokio::time::sleep(HEAD_TIME);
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
                // Counts only once a head has begun.
                _ = &mut deadline, if seen > 0 => return None,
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

/// Writes all of `out` for as long as the client keeps taking it.
async fn write(stream: &mut TcpStream, mut out: &[u8], stop: &watch::Receiver<()>) -> bool {
    let all = async {
        while !out.is_empty() {
            match tokio::time::timeout(IO_TIME, stream.write(out)).await {
                Ok(Ok(taken @ 1..)) => out = &out[taken..],
                _ => return false,
            }
        }
        true
    };
    let mut stop = stop.clone();
    let stopped = async {
        let _ = stop.changed().await;
        tokio::time::sleep(STOP_WRITE_TIME).await;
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

/// Serves `listener` until `stop` ends or this future is dropped. Either way no further
/// connection or request is taken, and a request that is being answered is finished; `stop`
/// also waits for that.
pub async fn serve<H>(listener: TcpListener, stop: impl Future<Output = ()>, handler: H)
where
    H: for<'a> Fn(&'a mut Request) -> Handled<'a> + Send + Sync + 'static,
{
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
            Ok((stream, _)) => {
                tokio::spawn(connection(stream, alive.subscribe(), handler.clone()));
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

async fn connection<H>(stream: TcpStream, stop: watch::Receiver<()>, handler: Arc<H>)
where
    H: for<'a> Fn(&'a mut Request) -> Handled<'a> + Send + Sync + 'static,
{
    let mut request = Request {
        head: Head::default(),
        stream,
        buf: Vec::new(),
        body: Decoder::new(crate::message::Framing::Length(0)),
        expects_continue: false,
    };
    // Waited for once per connection, not anew for every request, which all would queue for.
    let mut waiting = stop.clone();
    let stopped = waiting.changed();
    tokio::pin!(stopped);
    loop {
        let head = tokio::select! {
            biased;
            _ = &mut stopped => return,
            head = request.read_head(&stop) => head,
        };
        let Some(head) = head else {
            break;
        };
        let (http11, head_only) = (head.http11, head.method == "HEAD");
        let keep = head.keeps_alive();
        request.expects_continue = http11 && head.headers.has("expect", "100-continue");
        request.head = head;
        let response = handler(&mut request).await;
        // Neither a body that nobody read and is still on its way, nor a stop, is waited for.
        let again = keep && request.skip_body() && !stop.has_changed().unwrap_or(true);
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
