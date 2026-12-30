//! WebSocket (RFC 6455) without extensions or subprotocols: frames as bytes, the opening
//! handshake of both sides, and a socket over any stream. https://www.rfc-editor.org/rfc/rfc6455
use crate::{Client, ClientRequest, Error, Framing, Head, Stream, request_head, server::IO_TIME};
use hyperidle_domain::{base64, random, sha};
use std::io;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// The longest frame and the longest message that are read.
pub const MAX_FRAME: usize = 16 << 20;
pub const MAX_MESSAGE: usize = 64 << 20;
/// The least room for one read.
const READ: usize = 16 * 1024;

const CONTINUATION: u8 = 0;
const TEXT: u8 = 1;
const BINARY: u8 = 2;
const CLOSE: u8 = 8;
const PING: u8 = 9;
const PONG: u8 = 10;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Message {
    Text(String),
    Binary(Vec<u8>),
    Ping(Vec<u8>),
    Pong(Vec<u8>),
    /// The code and reason, if one was sent.
    Close(Option<(u16, String)>),
}

/// Why bytes are not a frame, as the close code that says so.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bad {
    Protocol = 1002,
    Utf8 = 1007,
    TooLarge = 1009,
}

impl std::fmt::Display for Bad {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Protocol => "not a WebSocket frame",
            Self::Utf8 => "text that is not UTF-8",
            Self::TooLarge => "the message is too large",
        })
    }
}

impl std::error::Error for Bad {}

/// Takes messages out of the bytes that carry them, in pieces of any size. It reserves nothing
/// for a length that is only announced.
#[derive(Debug)]
pub struct Reader {
    /// The other side masks what it sends: it is a client.
    masked: bool,
    /// The longest frame and message that are read.
    frame_most: usize,
    message_most: usize,
    head: [u8; 14],
    got: usize,
    frame: Option<Frame>,
    /// `TEXT` or `BINARY` while a message is unfinished, else 0.
    kind: u8,
    data: Vec<u8>,
    /// How much of `data` is known to be UTF-8.
    checked: usize,
    control: Vec<u8>,
}

#[derive(Clone, Copy, Debug)]
struct Frame {
    fin: bool,
    op: u8,
    mask: [u8; 4],
    /// Payload bytes still to come, and those already read.
    left: usize,
    read: usize,
}

impl Reader {
    /// A reader for the side that `server` says it is.
    pub fn new(server: bool) -> Self {
        Self {
            masked: server,
            frame_most: MAX_FRAME,
            message_most: MAX_MESSAGE,
            head: [0; 14],
            got: 0,
            frame: None,
            kind: 0,
            data: Vec::new(),
            checked: 0,
            control: Vec::new(),
        }
    }

    /// Reads on in `input`: how many of its bytes are used up, and a message if one is complete.
    pub fn read(&mut self, input: &[u8]) -> Result<(usize, Option<Message>), Bad> {
        let mut used = 0;
        let mut frame = match self.frame {
            Some(frame) => frame,
            None => loop {
                let need = head_length(&self.head[..self.got]);
                if self.got == need {
                    self.got = 0;
                    break self.begin(need)?;
                }
                let Some(&byte) = input.get(used) else {
                    return Ok((used, None));
                };
                self.head[self.got] = byte;
                self.got += 1;
                used += 1;
            },
        };
        let take = frame.left.min(input.len() - used);
        let into = if frame.op >= CLOSE {
            &mut self.control
        } else {
            &mut self.data
        };
        let start = into.len();
        into.extend_from_slice(&input[used..used + take]);
        if self.masked {
            mask(&mut into[start..], frame.mask, frame.read);
        }
        used += take;
        frame.left -= take;
        frame.read += take;
        if frame.left > 0 {
            self.frame = Some(frame);
            return Ok((used, None));
        }
        self.frame = None;
        Ok((used, self.end(frame)?))
    }

    /// The frame that a whole head of `length` bytes announces.
    fn begin(&mut self, length: usize) -> Result<Frame, Bad> {
        let head = &self.head[..length];
        let (fin, op, short) = (head[0] & 0x80 != 0, head[0] & 0x0f, head[1] & 0x7f);
        let masked = head[1] & 0x80 != 0;
        let known = match op {
            CONTINUATION => self.kind != 0,
            TEXT | BINARY => self.kind == 0,
            // Control frames are whole and short.
            CLOSE | PING | PONG => fin && short <= 125,
            _ => false,
        };
        // No extension gives the reserved bits a meaning.
        if head[0] & 0x70 != 0 || !known || masked != self.masked {
            return Err(Bad::Protocol);
        }
        let size = match short {
            126 => u64::from(u16::from_be_bytes([head[2], head[3]])),
            127 => u64::from_be_bytes(head[2..10].try_into().expect("eight bytes")),
            short => u64::from(short),
        };
        // A length is written in its shortest form.
        if (short == 126 && size < 126) || (short == 127 && size <= 0xffff) {
            return Err(Bad::Protocol);
        }
        if size > self.frame_most as u64
            || (op < CLOSE && size > (self.message_most - self.data.len()) as u64)
        {
            return Err(Bad::TooLarge);
        }
        if op == TEXT || op == BINARY {
            self.kind = op;
        }
        let mut mask = [0; 4];
        if masked {
            mask.copy_from_slice(&head[length - 4..]);
        }
        Ok(Frame {
            fin,
            op,
            mask,
            left: size as usize,
            read: 0,
        })
    }

    /// What a frame that is read whole completes.
    fn end(&mut self, frame: Frame) -> Result<Option<Message>, Bad> {
        let control = |this: &mut Self| std::mem::take(&mut this.control);
        Ok(match frame.op {
            PING => Some(Message::Ping(control(self))),
            PONG => Some(Message::Pong(control(self))),
            CLOSE => Some(Message::Close(close_of(&control(self))?)),
            _ => {
                if self.kind == TEXT {
                    match std::str::from_utf8(&self.data[self.checked..]) {
                        Ok(_) => self.checked = self.data.len(),
                        // A character may go on in the next frame.
                        Err(e) if e.error_len().is_none() && !frame.fin => {
                            self.checked += e.valid_up_to();
                        }
                        Err(_) => return Err(Bad::Utf8),
                    }
                }
                if !frame.fin {
                    return Ok(None);
                }
                let data = std::mem::take(&mut self.data);
                self.checked = 0;
                Some(match std::mem::take(&mut self.kind) {
                    TEXT => Message::Text(String::from_utf8(data).map_err(|_| Bad::Utf8)?),
                    _ => Message::Binary(data),
                })
            }
        })
    }
}

/// How long the head is that begins with `head`, as far as it tells.
fn head_length(head: &[u8]) -> usize {
    let Some(&second) = head.get(1) else {
        return 2;
    };
    let length = match second & 0x7f {
        126 => 2,
        127 => 8,
        _ => 0,
    };
    2 + length + if second & 0x80 != 0 { 4 } else { 0 }
}

fn close_of(payload: &[u8]) -> Result<Option<(u16, String)>, Bad> {
    let [high, low, reason @ ..] = payload else {
        return match payload {
            [] => Ok(None),
            _ => Err(Bad::Protocol),
        };
    };
    let reason = std::str::from_utf8(reason).map_err(|_| Bad::Utf8)?;
    Ok(Some(match u16::from_be_bytes([*high, *low]) {
        code @ (1000..=1003 | 1007..=1013 | 3000..=4999) => (code, reason.to_owned()),
        // A code that must not be sent is answered as a broken rule.
        _ => (Bad::Protocol as u16, "Protocol violation".to_owned()),
    }))
}

/// Applies `key` to bytes that begin `read` bytes into their payload.
fn mask(data: &mut [u8], mut key: [u8; 4], read: usize) {
    key.rotate_left(read % 4);
    let mut words = data.chunks_exact_mut(4);
    for word in &mut words {
        for (byte, key) in word.iter_mut().zip(key) {
            *byte ^= key;
        }
    }
    for (byte, key) in words.into_remainder().iter_mut().zip(key) {
        *byte ^= key;
    }
}

/// Appends a whole message as one frame, masked when `key` is given, as a client must.
pub fn write(out: &mut Vec<u8>, message: &Message, key: Option<[u8; 4]>) {
    let close;
    let (op, payload): (u8, &[u8]) = match message {
        Message::Text(text) => (TEXT, text.as_bytes()),
        Message::Binary(data) => (BINARY, data),
        Message::Ping(data) => (PING, data),
        Message::Pong(data) => (PONG, data),
        Message::Close(said) => {
            close = said.as_ref().map_or_else(Vec::new, |(code, reason)| {
                [&code.to_be_bytes()[..], reason.as_bytes()].concat()
            });
            (CLOSE, &close)
        }
    };
    let bit = if key.is_some() { 0x80 } else { 0 };
    out.reserve(payload.len() + 14);
    out.push(0x80 | op);
    match payload.len() {
        length @ 0..=125 => out.push(bit | length as u8),
        length @ 126..=0xffff => {
            out.push(bit | 126);
            out.extend_from_slice(&(length as u16).to_be_bytes());
        }
        length => {
            out.push(bit | 127);
            out.extend_from_slice(&(length as u64).to_be_bytes());
        }
    }
    out.extend_from_slice(key.as_ref().map_or(&[][..], |key| &key[..]));
    let start = out.len();
    out.extend_from_slice(payload);
    if let Some(key) = key {
        mask(&mut out[start..], key, 0);
    }
}

/// The `sec-websocket-accept` that answers `key`.
fn accept_of(key: &[u8]) -> String {
    base64::encode(sha::sha1(
        &[key, b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11"].concat(),
    ))
}

/// Opens a `ws` or `wss` address with `client`, within its time limits. The request is a `GET`
/// of that address, with what else the server is to be told.
pub async fn connect(client: &Client, mut request: ClientRequest) -> Result<WebSocket, Error> {
    if !request.url.starts_with("ws://") && !request.url.starts_with("wss://") {
        return Err(Error::Request);
    }
    let rest = request.url.strip_prefix("ws").ok_or(Error::Request)?;
    request.url = format!("http{rest}");
    let mut nonce = [0; 16];
    random::fill(&mut nonce).map_err(Error::Connect)?;
    let key = base64::encode(nonce);
    let request = request
        .header("connection", "Upgrade")
        .header("upgrade", "websocket")
        .header("sec-websocket-version", "13")
        .header("sec-websocket-key", &key);
    let response = client.send(&request).await?;
    let head = response.head();
    if head.status != 101 {
        return Err(Error::Refused(head.status));
    }
    let is = |name, value: &str| {
        head.headers
            .get(name)
            .is_some_and(|sent| sent.eq_ignore_ascii_case(value.as_bytes()))
    };
    if !head.http11
        || !is("upgrade", "websocket")
        || !head.headers.has("connection", "upgrade")
        || head.headers.get("sec-websocket-accept") != Some(accept_of(key.as_bytes()).as_bytes())
        || head.headers.get("sec-websocket-protocol").is_some()
        || head.headers.get("sec-websocket-extensions").is_some()
    {
        return Err(Error::Answer);
    }
    let (stream, early) = response.upgrade().ok_or(Error::Answer)?;
    Ok(WebSocket::new(stream, early, false))
}

/// The server's answer to a request that asks for a WebSocket; `None` when it does not.
pub fn answer(head: &Head) -> Option<String> {
    let key = head.headers.get("sec-websocket-key")?;
    let asks = head.method == "GET"
        && head.http11
        // A body would be taken for frames.
        && head.framing() == Ok(Framing::Length(0))
        && head.headers.has("connection", "upgrade")
        && head.headers.has("upgrade", "websocket")
        && head.headers.get("sec-websocket-version") == Some(b"13");
    asks.then(|| {
        format!(
            "HTTP/1.1 101 Switching Protocols\r\nconnection: Upgrade\r\nupgrade: websocket\r\n\
             sec-websocket-accept: {}\r\n\r\n",
            accept_of(key)
        )
    })
}

/// The server's side of the opening on a connection nothing has been read from. It judges nobody
/// and has no time limit: for trusted peers.
pub async fn accept<S>(mut stream: S) -> io::Result<(Head, WebSocket<S>)>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let mut buf = Vec::new();
    let (head, length) = loop {
        if let Some(found) = request_head(&buf).map_err(|_| invalid(Bad::Protocol))? {
            break found;
        }
        if stream.read_buf(&mut buf).await? == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
    };
    let answer = answer(&head).ok_or_else(|| invalid(Bad::Protocol))?;
    stream.write_all(answer.as_bytes()).await?;
    stream.flush().await?;
    buf.drain(..length);
    Ok((head, WebSocket::new(stream, buf, true)))
}

fn invalid(bad: Bad) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, bad)
}

/// An open connection. Every future of it may be dropped while it waits: what was read stays,
/// and what was half written is written first by the next call.
pub struct WebSocket<S = Stream> {
    stream: S,
    server: bool,
    reader: Reader,
    /// Read from the stream, used up to `at`.
    input: Vec<u8>,
    at: usize,
    /// Frames to write, written up to `sent`.
    out: Vec<u8>,
    sent: usize,
    /// The answer to the latest ping; only one ever waits.
    pong: Option<Vec<u8>>,
    /// We have said goodbye; nothing but that is sent any more.
    closing: bool,
    /// The other side has said goodbye; nothing more is read.
    closed: bool,
    /// Theirs, told once it is answered.
    goodbye: Option<Message>,
    /// How long the other side may take no byte.
    write_time: Option<std::time::Duration>,
}

impl<S: AsyncRead + AsyncWrite + Unpin> WebSocket<S> {
    /// `early` is what was read from the stream after the opening.
    pub fn new(stream: S, mut early: Vec<u8>, server: bool) -> Self {
        // The room of a long opening is not kept.
        early.shrink_to(READ);
        Self {
            stream,
            server,
            reader: Reader::new(server),
            input: early,
            at: 0,
            out: Vec::new(),
            sent: 0,
            pong: None,
            closing: false,
            closed: false,
            goodbye: None,
            write_time: None,
        }
    }

    /// For a peer that may be anyone: no message longer than `largest` is read, and a write
    /// that the other side does not take in time fails.
    pub fn bounded(mut self, largest: usize) -> Self {
        self.reader.frame_most = largest.min(MAX_FRAME);
        self.reader.message_most = largest;
        self.write_time = Some(IO_TIME);
        self
    }

    /// The next message. A ping is answered before the one after it is read; a close is
    /// answered before it is returned, even if the reply spans several calls.
    pub async fn receive(&mut self) -> io::Result<Message> {
        'receive: loop {
            self.flush().await?;
            if self.closed {
                return self
                    .goodbye
                    .take()
                    .ok_or_else(|| io::ErrorKind::ConnectionAborted.into());
            }
            while self.at < self.input.len() {
                let (used, message) = self.reader.read(&self.input[self.at..]).map_err(invalid)?;
                self.at += used;
                if let Some(message) = message {
                    match &message {
                        Message::Ping(data) if !self.closing => self.pong = Some(data.clone()),
                        Message::Close(_) => {
                            if !self.closing {
                                self.queue(&message)?;
                            }
                            self.closed = true;
                            self.goodbye = Some(message);
                            continue 'receive;
                        }
                        _ => {}
                    }
                    return Ok(message);
                }
            }
            self.input.clear();
            self.input.shrink_to(READ);
            self.at = 0;
            self.input.reserve(READ);
            if self.stream.read_buf(&mut self.input).await? == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
        }
    }

    fn queue(&mut self, message: &Message) -> io::Result<()> {
        let key = if self.server {
            None
        } else {
            let mut key = [0; 4];
            random::fill(&mut key)?;
            Some(key)
        };
        write(&mut self.out, message, key);
        if matches!(message, Message::Close(_)) {
            self.closing = true;
            self.pong = None;
        }
        Ok(())
    }

    pub async fn send(&mut self, message: Message) -> io::Result<()> {
        if self.closing {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        // A pending TLS write must be retried with the same bytes and length.
        if !self.out.is_empty() {
            self.flush().await?;
        }
        self.queue(&message)?;
        self.flush().await
    }

    /// Says goodbye; the other side's goodbye is what `receive` then gives.
    pub async fn close(&mut self) -> io::Result<()> {
        if self.closing {
            self.flush().await
        } else {
            self.send(Message::Close(None)).await
        }
    }

    /// Writes everything that is waiting.
    pub async fn flush(&mut self) -> io::Result<()> {
        loop {
            if self.sent == self.out.len() {
                self.out.clear();
                // A large message's room is not kept.
                self.out.shrink_to(READ);
                self.sent = 0;
                let Some(pong) = self.pong.take() else {
                    break;
                };
                self.queue(&Message::Pong(pong))?;
            }
            let writing = self.stream.write(&self.out[self.sent..]);
            let taken = match self.write_time {
                Some(time) => tokio::time::timeout(time, writing).await?,
                None => writing.await,
            };
            match taken? {
                0 => return Err(io::ErrorKind::WriteZero.into()),
                taken => self.sent += taken,
            }
        }
        self.stream.flush().await
    }
}

#[cfg(test)]
mod tests;
