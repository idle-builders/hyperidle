//! The one live connection to the workspace. The open screen states the topics it shows; the
//! connection subscribes by difference and says which of them changed.

use crate::local::{Connection, json};
use hyperidle_http::{
    Client, ClientRequest, Config,
    websocket::{self, Message, WebSocket},
};
use serde_json::Value;
use std::{
    collections::{BTreeSet, HashMap},
    future::Future,
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::{Duration, Instant},
};
use tokio::{
    runtime::Runtime,
    sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel},
    time::{sleep, timeout},
};

const RETRY: [u64; 5] = [1, 2, 4, 8, 15];
const WAIT: Duration = Duration::from_secs(8);
/// Silence before a WebSocket ping checks whether a half-open connection is still alive.
const PING: Duration = Duration::from_secs(30);
/// Largest frame taken from the server, which passes on a huddle's signal of up to 1 MiB.
const MAX_SERVER_FRAME: usize = 2 << 20;

#[derive(Debug, PartialEq)]
pub enum Event {
    /// Something under this topic changed.
    Changed(String),
    /// Connected again after a drop: what changed meanwhile was missed.
    Again,
    /// A huddle peer's signal.
    Signal {
        from: String,
        huddle: String,
        data: Value,
    },
    /// An open connection dropped.
    Dropped,
    /// Where someone has their cursor in a document, or that they have none: its version and
    /// the byte of its body.
    Cursor {
        document: String,
        user: String,
        at: Option<(u64, usize)>,
    },
}

/// Whose workspace to listen to.
pub type Who = Option<(Connection, String)>;

pub enum Order {
    Who(u64, Who),
    Topics(BTreeSet<String>),
    /// The huddle this window is in, told to the server.
    Huddle(Option<String>),
    /// Leaves the call and closes the socket as the app quits; the sender is dropped once that is done.
    Goodbye(Sender<()>),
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
    orders: UnboundedSender<Order>,
    events: Receiver<(u64, Event)>,
    who: Who,
    topics: BTreeSet<String>,
    huddle: Option<String>,
    epoch: u64,
}

impl Live {
    pub fn start(wake: impl Fn() + Send + 'static) -> Self {
        let (orders, inbox) = unbounded_channel();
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
            huddle: None,
            epoch: 0,
        }
    }

    /// A connection that is the test itself: what it is told, and what it hears.
    #[cfg(test)]
    pub(crate) fn stand_in() -> (Self, UnboundedReceiver<Order>, Sender<(u64, Event)>) {
        let (orders, told) = unbounded_channel();
        let (hears, events) = mpsc::channel();
        let live = Self {
            orders,
            events,
            who: None,
            topics: BTreeSet::new(),
            huddle: None,
            epoch: 0,
        };
        (live, told, hears)
    }

    /// States which huddle this window is in, after [`Self::show`]: a change of person leaves
    /// the old call on the old socket.
    pub fn huddle(&mut self, huddle: Option<String>) {
        if self.huddle != huddle {
            self.huddle = huddle.clone();
            self.order(Order::Huddle(huddle));
        }
    }

    /// Tells the server the app is quitting, so that its call is left at once. It waits briefly
    /// for that to go out, as the process ends next.
    pub fn goodbye(&self) {
        let (done, closed) = mpsc::channel();
        self.order(Order::Goodbye(done));
        let _ = closed.recv_timeout(Duration::from_millis(500));
    }

    /// States who is here and what is shown. Only a difference is passed on.
    pub fn show(&mut self, who: Who, topics: BTreeSet<String>) {
        if self.who != who {
            if !same_who(&self.who, &who) {
                self.huddle = None;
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

    #[cfg(test)]
    pub(crate) fn stated(&self) -> Option<&str> {
        self.huddle.as_deref()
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

fn run(mut orders: UnboundedReceiver<Order>, mut emit: impl FnMut(u64, Event)) {
    use tokio::sync::mpsc::error::TryRecvError;
    let mut socket = Socket::default();
    loop {
        loop {
            match orders.try_recv() {
                Ok(order) => socket.apply(order, &mut emit),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return,
            }
        }
        if let Some(order) = socket.tick(Instant::now, orders.recv(), &mut emit) {
            let Some(order) = order else { break };
            socket.apply(order, &mut emit);
        }
    }
}

/// What ends a wait on an open socket.
enum Woke<T> {
    Order(T),
    Frame(std::io::Result<Message>),
    Due,
}

struct Socket {
    client: Client,
    /// Runs the socket on this thread.
    runtime: Runtime,
    epoch: u64,
    who: Who,
    topics: BTreeSet<String>,
    subscribed: BTreeSet<String>,
    huddle: Option<String>,
    /// The huddle last told on this connection.
    said: Option<String>,
    ws: Option<WebSocket>,
    failures: usize,
    retry: Option<Instant>,
    was_open: bool,
    /// Subscriptions sent on this connection and not yet answered, counted by topic.
    owed: HashMap<String, usize>,
    opened: Instant,
    waiting_since: Option<Instant>,
    again: bool,
    heard: Instant,
    pinged: Option<Instant>,
}

impl Default for Socket {
    fn default() -> Self {
        let now = Instant::now();
        Self {
            client: Client::new(Config {
                timeout: Some(WAIT),
                ..Config::default()
            }),
            runtime: tokio::runtime::Builder::new_current_thread()
                .enable_io()
                .enable_time()
                .build()
                .expect("a runtime for the live connection"),
            epoch: 0,
            who: None,
            topics: BTreeSet::new(),
            subscribed: BTreeSet::new(),
            huddle: None,
            said: None,
            ws: None,
            failures: 0,
            retry: None,
            was_open: false,
            owed: HashMap::new(),
            opened: now,
            waiting_since: None,
            again: false,
            heard: now,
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
            let _ = self
                .runtime
                .block_on(async { timeout(WAIT, ws.close()).await });
            true
        } else {
            false
        }
    }

    fn apply(&mut self, order: Order, emit: &mut dyn FnMut(u64, Event)) {
        match order {
            Order::Who(epoch, who) => {
                // A restarted workspace is the same person's: what was missed is read again.
                let same = same_who(&self.who, &who);
                self.was_open &= same;
                if !same {
                    self.unsay();
                }
                self.close();
                self.epoch = epoch;
                self.who = who;
            }
            Order::Topics(topics) => self.topics = topics,
            Order::Huddle(huddle) => {
                if self.huddle != huddle && huddle.is_some() && self.said == huddle {
                    self.said = None;
                }
                self.huddle = huddle;
            }
            Order::Goodbye(_done) => {
                self.who = None;
                self.unsay();
                self.close();
            }
            Order::Send(frame) => {
                // What is shown is subscribed first: a cursor counts only from a follower.
                if self.ws.is_some() && !(self.sync_topics() && self.send(Message::Text(frame))) {
                    self.drop_socket(Instant::now(), emit);
                }
            }
            Order::Reconnect => {
                if self.close() {
                    emit(self.epoch, Event::Dropped);
                }
            }
        }
    }

    /// Whether it went out in time; `false` without a connection.
    fn send(&mut self, message: Message) -> bool {
        let Some(ws) = &mut self.ws else { return false };
        self.runtime
            .block_on(async { timeout(WAIT, ws.send(message)).await })
            .is_ok_and(|sent| sent.is_ok())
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
        if self.ws.is_none() {
            return false;
        }
        if self.topics == self.subscribed {
            return true;
        }
        let added: Vec<String> = self.topics.difference(&self.subscribed).cloned().collect();
        let changes: Vec<_> = added
            .iter()
            .map(|t| ("subscribe", t.as_str()))
            .chain(
                self.subscribed
                    .difference(&self.topics)
                    .map(|t| ("unsubscribe", t.as_str())),
            )
            .map(|(kind, topic)| {
                crate::reader::object([("type", kind.into()), ("topic", topic.into())]).to_string()
            })
            .collect();
        let ok = changes
            .into_iter()
            .all(|frame| self.send(Message::Text(frame)));
        for topic in added {
            *self.owed.entry(topic).or_default() += 1;
        }
        if ok {
            self.subscribed.clone_from(&self.topics);
        }
        ok
    }

    fn sync_huddle(&mut self) -> bool {
        if self.said == self.huddle {
            return true;
        }
        let frame = serde_json::json!({"type":"huddle","huddleId":self.huddle});
        self.said.clone_from(&self.huddle);
        self.send(Message::Text(frame.to_string()))
    }

    /// Leaves the call told on this connection, at once: closing alone keeps the place.
    fn unsay(&mut self) {
        self.huddle = None;
        self.sync_huddle();
    }

    /// Connects when due, brings the subscriptions up to date, then waits for one frame, for what
    /// is next due or for `order`, whose value it returns. Connecting takes a while: what follows
    /// it is counted from its end.
    fn tick<T>(
        &mut self,
        mut clock: impl FnMut() -> Instant,
        order: impl Future<Output = T>,
        emit: &mut dyn FnMut(u64, Event),
    ) -> Option<T> {
        if self.who.is_none() || self.topics.is_empty() {
            self.close();
            self.was_open = false;
            return Some(self.runtime.block_on(order));
        }
        let mut now = clock();
        let opened = self.ws.is_none();
        if opened {
            if let Some(at) = self.retry.filter(|&at| now < at) {
                return self
                    .runtime
                    .block_on(async { timeout(at - now, order).await.ok() });
            }
            self.ws = self
                .who
                .as_ref()
                .and_then(|(link, _)| dial(&self.runtime, &self.client, link));
            now = clock();
            if self.ws.is_none() {
                self.later(now);
                return None;
            }
            self.retry = None;
            self.waiting_since = None;
            self.subscribed.clear();
            self.said = None;
            self.owed.clear();
            self.opened = now;
            self.heard = now;
            self.again = std::mem::replace(&mut self.was_open, true);
        }
        if !self.sync_topics() || !self.sync_huddle() {
            self.drop_socket(clock(), emit);
            return None;
        }
        if !self.owed.is_empty() {
            self.waiting_since.get_or_insert(now);
        }
        // A ping when the server has been silent, its pong, or the answer to a subscription.
        let mut due = self.pinged.map_or(self.heard + PING, |at| at + WAIT);
        if let Some(at) = self.waiting_since.filter(|_| !self.owed.is_empty()) {
            due = due.min(at + WAIT);
        }
        let ws = self.ws.as_mut()?;
        let woke = self.runtime.block_on(async {
            tokio::select! {
                biased;
                order = order => Woke::Order(order),
                frame = ws.receive() => Woke::Frame(frame),
                () = sleep(due.saturating_duration_since(clock())) => Woke::Due,
            }
        });
        now = clock();
        // Before the frame: after sleep the first read may already see a closed connection.
        if self.owed.is_empty() && now.saturating_duration_since(self.opened) >= WAIT {
            self.failures = 0;
        }
        let mut ordered = None;
        match woke {
            Woke::Order(order) => ordered = Some(order),
            Woke::Frame(Ok(Message::Close(_)) | Err(_)) => self.drop_socket(now, emit),
            Woke::Frame(Ok(msg)) => {
                self.heard = now;
                self.pinged = None;
                if let Message::Text(text) = msg
                    && let Some(frame) = json(&text)
                {
                    if let Some(topic) = answered_topic(&frame) {
                        if let Some(count) = self.owed.get_mut(topic) {
                            *count -= 1;
                            if *count == 0 {
                                self.owed.remove(topic);
                            }
                            self.waiting_since = (!self.owed.is_empty()).then_some(now);
                        }
                    } else if let Some(event) = event(frame) {
                        emit(self.epoch, event);
                    }
                }
            }
            Woke::Due => {
                if let Some(at) = self.pinged {
                    if now.saturating_duration_since(at) >= WAIT {
                        self.drop_socket(now, emit);
                    }
                } else if now.saturating_duration_since(self.heard) >= PING {
                    if self.send(Message::Ping(Vec::new())) {
                        self.pinged = Some(now);
                    } else {
                        self.drop_socket(now, emit);
                    }
                }
            }
        }
        // Only once every subscription is answered: nothing that changes from here on is missed.
        if self.ws.is_none() {
            return ordered;
        }
        if self.owed.is_empty() {
            if std::mem::take(&mut self.again) {
                emit(self.epoch, Event::Again);
            }
        } else if self
            .waiting_since
            .is_some_and(|at| now.saturating_duration_since(at) >= WAIT)
        {
            self.drop_socket(now, emit);
        }
        ordered
    }
}

/// The topic a subscription answer names, if the frame is one.
fn answered_topic(frame: &Value) -> Option<&str> {
    matches!(
        frame.get("type").and_then(Value::as_str),
        Some("subscribed" | "forbidden")
    )
    .then(|| frame.get("topic")?.as_str())
    .flatten()
}

/// What a frame says. Anything else is ignored.
fn event(mut frame: Value) -> Option<Event> {
    let field = |frame: &Value, name| {
        frame
            .get(name)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    match field(&frame, "type")?.as_str() {
        "update" => field(&frame, "topic").map(Event::Changed),
        "signal" => Some(Event::Signal {
            from: field(&frame, "from")?,
            huddle: field(&frame, "huddleId")?,
            data: frame.get_mut("data").map(Value::take).unwrap_or_default(),
        }),
        "cursor" => Some(Event::Cursor {
            document: field(&frame, "document")?,
            user: field(&frame, "user")?,
            at: frame
                .get("version")
                .and_then(Value::as_u64)
                .zip(frame.get("at").and_then(Value::as_u64))
                .map(|(version, at)| (version, usize::try_from(at).unwrap_or(usize::MAX))),
        }),
        _ => None,
    }
}

fn dial(runtime: &Runtime, client: &Client, link: &Connection) -> Option<WebSocket> {
    let base = link.endpoint.to_string();
    let url = format!("ws{}/api/ws", base.strip_prefix("http")?);
    let request = ClientRequest::get(url).header("X-API-Key", &link.key);
    runtime
        .block_on(websocket::connect(client, request))
        .ok()
        .map(|ws| ws.bounded(MAX_SERVER_FRAME))
}

#[cfg(test)]
mod tests;
