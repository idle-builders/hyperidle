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
        if std::mem::take(&mut self.expects_continue) && !self.body.done() {
            self.stream
                .write_all(b"HTTP/1.1 100 Continue\r\n\r\n")
                .await
                .map_err(|_| BodyError::Broken)?;
        }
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
            // A body comes in larger pieces than a head.
            self.buf.reserve(8 * READ);
            if !matches!(read(&mut self.stream, &mut self.buf).await, Ok(1..)) {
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
    async fn read_head(&mut self) -> Option<Head> {
        let deadline = tokio::time::sleep(HEAD_TIME);
        tokio::pin!(deadline);
        let mut seen = 0usize;
        loop {
            // Parsing again after each of a long head's many pieces would cost its square.
            let ended = self.buf[seen.saturating_sub(3)..]
                .windows(2)
                .any(|w| w == b"\n\n" || w == b"\n\r");
            seen = self.buf.len();
            if seen > 0 && (seen < 4096 || ended || seen >= MAX_HEAD) {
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
                        self.send(Response::new(bad as u16), true, false, false)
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
    ) -> bool {
        let mut out = response_head(
            response.status,
            http11,
            &response.fields,
            response.body.len(),
            keep,
        )
        .into_bytes();
        if !head_only {
            out.extend_from_slice(&response.body);
        }
        self.stream.write_all(&out).await.is_ok()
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
            head = request.read_head() => head,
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
        if !request.send(response, http11, again, head_only).await {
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
