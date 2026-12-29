//! The one live connection to the workspace. The open screen states the topics it shows; the
//! connection subscribes by difference and says which of them changed.

use crate::local::{Connection, json};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use rune_http::{Client, Request};
use serde_json::Value;
use std::{
    collections::BTreeSet,
    io::{self, Read, Write},
    net::{TcpStream, ToSocketAddrs},
    sync::mpsc::{self, Receiver, RecvTimeoutError, Sender},
    thread,
    time::{Duration, Instant},
};
use tungstenite::{Message, WebSocket};

const RETRY: [u64; 5] = [1, 2, 4, 8, 15];
const WAIT: Duration = Duration::from_secs(8);
/// How long one read of an open socket waits before new orders are looked at.
const READ: Duration = Duration::from_millis(50);
/// Silence before a WebSocket ping checks whether a half-open connection is still alive.
const PING: Duration = Duration::from_secs(30);

#[derive(Debug, PartialEq)]
pub enum Event {
    /// Something under this topic changed.
    Changed(String),
    /// Connected again after a drop: what changed meanwhile was missed.
    Again,
    /// A huddle peer's signal; `data` is its JSON.
    Signal {
        from: String,
        huddle: String,
        data: String,
    },
    /// An open connection dropped.
    Dropped,
}

/// Whose workspace to listen to.
pub type Who = Option<(Connection, String)>;

pub enum Order {
    Who(u64, Who),
    Topics(BTreeSet<String>),
    /// A frame to send while connected.
    Send(String),
    /// The socket may be dead, as after sleep: connect again now.
    Reconnect,
}

fn same_who(a: &Who, b: &Who) -> bool {
    matches!((a, b), (Some((x, u)), Some((y, v))) if x.workspace == y.workspace && u == v)
}

/// The window's side of the connection.
pub struct Live {
    orders: Sender<Order>,
    events: Receiver<(u64, Event)>,
    who: Who,
    topics: BTreeSet<String>,
    epoch: u64,
}

impl Live {
    pub fn start(wake: impl Fn() + Send + 'static) -> Self {
        let (orders, inbox) = mpsc::channel();
        let (out, events) = mpsc::channel();
        thread::spawn(move || {
            run(inbox, move |epoch, event| {
                let _ = out.send((epoch, event));
                wake();
            })
        });
        Self {
            orders,
            events,
            who: None,
            topics: BTreeSet::new(),
            epoch: 0,
        }
    }

    /// States who is here and what is shown. Only a difference is passed on.
    pub fn show(&mut self, who: Who, topics: BTreeSet<String>) {
        if self.who != who {
            if !same_who(&self.who, &who) {
                self.epoch = self.epoch.wrapping_add(1);
            }
            self.who = who.clone();
            self.order(Order::Who(self.epoch, who));
        }
        if self.topics != topics {
            self.topics = topics.clone();
            self.order(Order::Topics(topics));
        }
    }

    pub fn order(&self, order: Order) {
        let _ = self.orders.send(order);
    }

    pub fn next(&self) -> Option<Event> {
        while let Ok((epoch, event)) = self.events.try_recv() {
            if epoch == self.epoch {
                return Some(event);
            }
        }
        None
    }
}

fn run(orders: Receiver<Order>, mut emit: impl FnMut(u64, Event)) {
    let mut socket = Socket::default();
    loop {
        let first = if socket.ws.is_some() {
            Err(RecvTimeoutError::Timeout)
        } else if let Some(at) = socket.retry {
            orders.recv_timeout(at.saturating_duration_since(Instant::now()))
        } else {
            orders.recv().map_err(|_| RecvTimeoutError::Disconnected)
        };
        match first {
            Ok(order) => socket.apply(order, &mut emit),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        loop {
            match orders.try_recv() {
                Ok(order) => socket.apply(order, &mut emit),
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => return,
            }
        }
        socket.tick(Instant::now(), &mut emit);
    }
}

struct Socket {
    client: Client,
    tls: Option<native_tls::TlsConnector>,
    epoch: u64,
    who: Who,
    topics: BTreeSet<String>,
    subscribed: BTreeSet<String>,
    ws: Option<WebSocket<Stream>>,
    failures: usize,
    retry: Option<Instant>,
    was_open: bool,
    heard: Instant,
    pinged: Option<Instant>,
}

impl Default for Socket {
    fn default() -> Self {
        Self {
            client: crate::transport::client(),
            tls: native_tls::TlsConnector::new().ok(),
            epoch: 0,
            who: None,
            topics: BTreeSet::new(),
            subscribed: BTreeSet::new(),
            ws: None,
            failures: 0,
            retry: None,
            was_open: false,
            heard: Instant::now(),
            pinged: None,
        }
    }
}

impl Socket {
    fn close(&mut self) -> bool {
        self.retry = None;
        self.failures = 0;
        self.pinged = None;
        if let Some(mut ws) = self.ws.take() {
            let _ = ws.close(None);
            let _ = ws.flush();
            true
        } else {
            false
        }
    }

    fn apply(&mut self, order: Order, emit: &mut dyn FnMut(u64, Event)) {
        match order {
            Order::Who(epoch, who) => {
                // A restarted workspace is the same person's: what was missed is read again.
                self.was_open &= same_who(&self.who, &who);
                self.close();
                self.epoch = epoch;
                self.who = who;
            }
            Order::Topics(topics) => self.topics = topics,
            Order::Send(frame) => {
                if let Some(ws) = &mut self.ws {
                    let _ = ws.send(Message::text(frame));
                }
            }
            Order::Reconnect => {
                if self.close() {
                    emit(self.epoch, Event::Dropped);
                }
            }
        }
    }

    fn later(&mut self, now: Instant) {
        let wait = RETRY[self.failures.min(RETRY.len() - 1)];
        self.retry = Some(now + Duration::from_secs(wait));
        self.failures += 1;
    }

    fn drop_socket(&mut self, now: Instant, emit: &mut dyn FnMut(u64, Event)) {
        self.ws = None;
        self.pinged = None;
        emit(self.epoch, Event::Dropped);
        self.later(now);
    }

    fn sync_topics(&mut self) -> bool {
        let Some(ws) = &mut self.ws else { return false };
        let changes: Vec<_> = self
            .topics
            .difference(&self.subscribed)
            .map(|t| ("subscribe", t))
            .chain(
                self.subscribed
                    .difference(&self.topics)
                    .map(|t| ("unsubscribe", t)),
            )
            .map(|(kind, topic)| {
                crate::reader::object([("type", kind.into()), ("topic", topic.as_str().into())])
                    .to_string()
            })
            .collect();
        let ok = changes
            .into_iter()
            .try_for_each(|frame| ws.send(Message::text(frame)))
            .is_ok();
        if ok {
            self.subscribed.clone_from(&self.topics);
        }
        ok
    }

    /// Connects when due, brings the subscriptions up to date and reads one frame.
    fn tick(&mut self, now: Instant, emit: &mut dyn FnMut(u64, Event)) {
        if self.who.is_none() || self.topics.is_empty() {
            self.close();
            self.was_open = false;
            return;
        }
        let opened = self.ws.is_none();
        if opened {
            if self.retry.is_some_and(|at| now < at) {
                return;
            }
            self.ws = self
                .who
                .as_ref()
                .and_then(|(link, _)| dial(&self.client, self.tls.as_ref(), link));
            if self.ws.is_none() {
                return self.later(now);
            }
            self.retry = None;
            self.failures = 0;
            self.subscribed.clear();
            self.heard = now;
        }
        if !self.sync_topics() {
            return self.drop_socket(now, emit);
        }
        // Only once subscribed: nothing that changes from here on is missed.
        if opened && std::mem::replace(&mut self.was_open, true) {
            emit(self.epoch, Event::Again);
        }
        let Some(ws) = &mut self.ws else { return };
        match ws.read() {
            Ok(Message::Close(_)) => self.drop_socket(now, emit),
            Ok(msg) => {
                self.heard = now;
                self.pinged = None;
                if let Message::Text(text) = msg
                    && let Some(event) = event(&text)
                {
                    emit(self.epoch, event);
                }
            }
            Err(tungstenite::Error::Io(e))
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                if let Some(at) = self.pinged {
                    if now.saturating_duration_since(at) >= WAIT {
                        self.drop_socket(now, emit);
                    }
                } else if now.saturating_duration_since(self.heard) >= PING {
                    if ws.send(Message::Ping(vec![].into())).is_ok() {
                        self.pinged = Some(now);
                    } else {
                        self.drop_socket(now, emit);
                    }
                }
            }
            Err(_) => self.drop_socket(now, emit),
        }
    }
}

/// What a frame says. Anything else is ignored.
fn event(text: &str) -> Option<Event> {
    let frame = json(text)?;
    let field = |name| {
        frame
            .get(name)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    match field("type")?.as_str() {
        "update" => field("topic").map(Event::Changed),
        "signal" => Some(Event::Signal {
            from: field("from")?,
            huddle: field("huddleId")?,
            data: frame.get("data").unwrap_or(&Value::Null).to_string(),
        }),
        _ => None,
    }
}

fn dial(
    client: &Client,
    tls: Option<&native_tls::TlsConnector>,
    link: &Connection,
) -> Option<WebSocket<Stream>> {
    let reply = client
        .send(
            &Request::post(format!("{}/api/auth/ws-token", link.endpoint))
                .header("X-API-Key", &link.key)
                .header("Content-Type", "application/json")
                .body(b"{}".to_vec())
                .timeout(WAIT),
        )
        .ok()?;
    if reply.status() != 200 {
        return None;
    }
    let body = reply.read_to_end_limited(64 * 1024).ok()?;
    let data = json(std::str::from_utf8(&body).ok()?)?;
    let token = data.get("token")?.as_str().filter(|t| !t.is_empty())?;
    let base = link.endpoint.to_string();
    let url = format!(
        "ws{}/api/ws?token={}",
        base.strip_prefix("http")?,
        utf8_percent_encode(token, NON_ALPHANUMERIC)
    );
    let uri: tungstenite::http::Uri = url.parse().ok()?;
    let secure = uri.scheme_str() == Some("wss");
    let host = uri.host()?.trim_matches(['[', ']']);
    let port = uri.port_u16().unwrap_or(if secure { 443 } else { 80 });
    let tcp = (host, port)
        .to_socket_addrs()
        .ok()?
        .find_map(|address| TcpStream::connect_timeout(&address, WAIT).ok())?;
    tcp.set_read_timeout(Some(WAIT)).ok()?;
    tcp.set_write_timeout(Some(WAIT)).ok()?;
    let timer = tcp.try_clone().ok()?;
    let stream = if secure {
        Stream::Tls(Box::new(tls?.connect(host, tcp).ok()?))
    } else {
        Stream::Plain(tcp)
    };
    let (ws, _) = tungstenite::client(url.as_str(), stream).ok()?;
    timer.set_read_timeout(Some(READ)).ok()?;
    Some(ws)
}

enum Stream {
    Plain(TcpStream),
    Tls(Box<native_tls::TlsStream<TcpStream>>),
}

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Plain(s) => s.read(buf),
            Self::Tls(s) => s.read(buf),
        }
    }
}

impl Write for Stream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Self::Plain(s) => s.write(buf),
            Self::Tls(s) => s.write(buf),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Plain(s) => s.flush(),
            Self::Tls(s) => s.flush(),
        }
    }
}

#[cfg(test)]
mod tests;
