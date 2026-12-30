//! The live connections: who is connected, what each follows, and the way out to it.
mod delivery;
mod huddles;
use super::*;
use delivery::{Command, Out, Work};
use hyperidle_http::{
    Place, Request, form_decode,
    websocket::{self, Message, WebSocket},
};
use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::{net::TcpStream, time::Instant};
use tokio_postgres::Client;

#[derive(Clone)]
pub struct Inbox {
    /// Whoever holds this lock does not wait for anything.
    open: Arc<Mutex<Open>>,
    work: mpsc::UnboundedSender<Work>,
    /// Held by the one task that delivers.
    queued: Arc<tokio::sync::Mutex<mpsc::UnboundedReceiver<Work>>>,
    /// The connection that writes.
    pub(super) db: Arc<tokio::sync::RwLock<Client>>,
    /// What answers that change nothing are read on.
    readers: [Arc<tokio::sync::RwLock<Client>>; 2],
    pub(super) ready: Arc<tokio::sync::Notify>,
    /// Key lookups under way at once on the writing connection.
    pub(super) lookups: Arc<tokio::sync::Semaphore>,
}

#[derive(Default)]
struct Open {
    delivering: bool,
    last: u64,
    all: HashMap<u64, Connection>,
}

struct Connection {
    /// Empty for the deployment key.
    actor: String,
    hash: String,
    runner: bool,
    topics: HashSet<String>,
    /// `None` once it is to end.
    out: Option<mpsc::Sender<Out>>,
}

impl Open {
    /// Never waits: a connection that is this far behind is ended.
    fn send(&mut self, id: u64, out: Out) {
        if let Some(connection) = self.all.get_mut(&id)
            && let Some(way) = &connection.out
            && way.try_send(out).is_err()
        {
            connection.out = None;
        }
    }

    fn end(&mut self, id: u64) {
        if let Some(connection) = self.all.get_mut(&id) {
            connection.out = None;
        }
    }
}

impl Inbox {
    pub fn new(db: Arc<tokio::sync::RwLock<Client>>) -> Self {
        let (work, queued) = mpsc::unbounded_channel();
        Self {
            open: Default::default(),
            work,
            queued: Arc::new(tokio::sync::Mutex::new(queued)),
            readers: [db.clone(), db.clone()],
            db,
            ready: Arc::default(),
            lookups: Arc::new(tokio::sync::Semaphore::new(32)),
        }
    }

    /// Reads on connections of their own, so that a send never waits for a read. The server
    /// gives two that are read-only at the database. Without them the one connection does both.
    pub fn reading_on(mut self, readers: [Client; 2]) -> Self {
        self.readers = readers.map(|db| Arc::new(tokio::sync::RwLock::new(db)));
        self
    }

    /// The first reading connection to be free.
    pub(super) async fn reader(&self) -> tokio::sync::RwLockWriteGuard<'_, Client> {
        tokio::select! {
            db = self.readers[0].write() => db,
            db = self.readers[1].write() => db,
        }
    }

    fn open(&self) -> MutexGuard<'_, Open> {
        self.open.lock().unwrap()
    }

    pub(super) fn revoke(&self, hash: &str) {
        for connection in self.open().all.values_mut() {
            if connection.hash == hash {
                connection.out = None;
            }
        }
    }

    /// `thread` is the conversation the change is in: who may not see it does not hear of it
    /// under a topic that everybody follows.
    pub(super) fn publish(&self, topic: String, thread: Option<String>) {
        self.ready.notify_one();
        // Without a connection there is nobody to tell.
        if !self.open().all.is_empty() {
            let _ = self.work.send(Work::Changed { topic, thread });
        }
    }

    /// Publish a content-free invalidation after the owning transaction commits.
    pub fn changed(&self, topic: String) {
        self.publish(topic, None);
    }

    pub(super) fn inserted(&self, recipient: String) {
        self.changed(format!("user:{recipient}"));
    }

    /// The caller supplies the authenticated recipient. The single statement
    /// commits before the nudge. A receiver always rereads authoritative rows.
    pub async fn mark_read(
        &self,
        recipient: &str,
        ids: &[&str],
    ) -> Result<u64, tokio_postgres::Error> {
        if ids.is_empty() || recipient.is_empty() {
            return Ok(0);
        }
        let count = self
            .db
            .read()
            .await
            .execute(
                "UPDATE inbox SET read_at=$1,seen_at=$1 WHERE user_id=$2 AND id=ANY($3)",
                &[&now(), &recipient, &ids],
            )
            .await?;
        if count > 0 {
            self.changed(format!("user:{recipient}"));
        }
        Ok(count)
    }

    pub(super) fn add_presence(&self, rows: &mut [Value]) {
        let open = self.open();
        let mut direct = HashSet::new();
        let mut runners = HashSet::new();
        for connection in open.all.values().filter(|c| !c.actor.is_empty()) {
            direct.insert(connection.actor.as_str());
            if connection.runner {
                runners.insert(connection.actor.as_str());
            }
        }
        for row in rows {
            let direct = row["id"].as_str().is_some_and(|id| direct.contains(id));
            let owned_run = row["run"] == true
                && row["ownerUserId"]
                    .as_str()
                    .is_some_and(|id| runners.contains(id));
            row["runnerConnected"] = json!(direct || owned_run);
        }
    }

    fn connected(&self, actor: String, hash: String, runner: bool) -> (Entry, mpsc::Receiver<Out>) {
        let (out, queued) = mpsc::channel(128);
        let told = !actor.is_empty();
        let id = {
            let mut open = self.open();
            open.last += 1;
            let id = open.last;
            let connection = Connection {
                actor,
                hash,
                runner,
                topics: HashSet::new(),
                out: Some(out),
            };
            open.all.insert(id, connection);
            id
        };
        if told {
            self.changed("users".into());
        }
        let inbox = self.clone();
        (Entry { inbox, id }, queued)
    }

    fn ask(&self, id: u64, command: Command) {
        let _ = self.work.send(Work::Asked(id, command));
    }

    fn has(&self, actor: &str) -> bool {
        self.open().all.values().any(|c| c.actor == actor)
    }
}

/// A connection's place among the open ones, given up when it is dropped.
struct Entry {
    inbox: Inbox,
    id: u64,
}

impl Drop for Entry {
    fn drop(&mut self) {
        let Some(Connection { actor, .. }) = self.inbox.open().all.remove(&self.id) else {
            return;
        };
        if self.inbox.open().all.is_empty() {
            let _ = self.inbox.work.send(Work::Idle);
        }
        if actor.is_empty() {
            return;
        }
        self.inbox.changed("users".into());
        if !self.inbox.has(&actor) {
            let inbox = self.inbox.clone();
            tokio::spawn(async move {
                if inbox.leave_huddles(&actor).await.is_err() {
                    hyperidle_domain::log::warn(
                        "server",
                        "Could not leave disconnected huddles",
                        serde_json::Value::Null,
                    )
                }
            });
        }
    }
}

// What one live connection, which anyone with a key may open, holds at most.
/// A client sends commands and a huddle's setup, of a few kilobytes.
const LARGEST_MESSAGE: usize = 1 << 20;
/// Topics of one connection, and the length of one; a window or a runner follows some dozens.
const MOST_TOPICS: usize = if cfg!(test) { 2 } else { 4096 };
const LONGEST_TOPIC: usize = 512;
/// A ping this often, and the end of a connection that has said nothing for this long.
const PING: Duration = Duration::from_millis(if cfg!(test) { 100 } else { 30_000 });
const SILENCE: Duration = Duration::from_millis(if cfg!(test) { 600 } else { 90_000 });

/// Whether a browser page that opens this is our own. Our clients name no origin.
fn own_origin(head: &hyperidle_http::Head) -> bool {
    let mut origins = head.headers.all("origin");
    let Some(origin) = origins.next() else {
        return true;
    };
    let host = head.headers.get("host").unwrap_or_default();
    origins.next().is_none()
        && [&b"http://"[..], b"https://"].iter().any(|scheme| {
            origin
                .strip_prefix(*scheme)
                .is_some_and(|rest| rest.eq_ignore_ascii_case(host))
        })
}

/// Takes over the connection of a request whose sender has been judged.
pub(super) fn upgrade(
    ws: &Workspace,
    request: &Request,
    Person { id, hash, .. }: Person,
    sender: Option<Place<Option<std::net::IpAddr>>>,
) -> Response {
    let head = &request.head;
    if !own_origin(head) {
        return crate::answered(Err(crate::forbidden()));
    }
    let Some(answer) = websocket::answer(head) else {
        return crate::json_response(400, &json!({"error":"WebSocket upgrade required"}));
    };
    let runner = form_decode(head.query().unwrap_or_default())
        .iter()
        .find(|(name, _)| name == "runner")
        .is_some_and(|(_, value)| value == "1");
    let ws = ws.clone();
    Response::switch(answer, move |stream, early| async move {
        let socket = WebSocket::new(stream, early, true).bounded(LARGEST_MESSAGE);
        serve(socket, ws, id, hash, runner).await;
        drop(sender);
    })
}

async fn serve(
    mut socket: WebSocket<TcpStream>,
    ws: Workspace,
    actor: String,
    hash: String,
    runner: bool,
) {
    let deployment = actor.is_empty();
    let inbox = &ws.inbox;
    let (entry, mut queued) = inbox.connected(actor, hash, runner);
    delivery::start(&ws);
    let id = entry.id;
    // Entered first and checked second: a key that ends from here on ends this connection.
    inbox.ask(id, Command::Hello);
    // Nothing more is read until that is answered.
    let mut waiting = true;
    let mut reply: Option<String> = None;
    let mut ping = tokio::time::interval_at(Instant::now() + PING, PING);
    let mut heard = Instant::now();
    // Nothing more is sent to a connection that failed a send or ended without a goodbye.
    let mut gone = false;
    loop {
        if let Some(text) = reply.take()
            && socket.send(Message::Text(text)).await.is_err()
        {
            gone = true;
            break;
        }
        tokio::select! {
            _ = ping.tick() => {
                if heard.elapsed() >= SILENCE || socket.send(Message::Ping(Vec::new())).await.is_err() {
                    gone = true;
                    break;
                }
            }
            out = queued.recv() => {
                // What is still queued for a connection that is to end is not sent.
                let Some(out) = out.filter(|_| !queued.is_closed()) else { break };
                match out {
                    Out::Frame(frame) => reply = Some(frame),
                    Out::Answer(answer) => {
                        waiting = false;
                        reply = answer;
                    }
                }
            }
            frame = socket.receive(), if !waiting => {
                heard = Instant::now();
                let text = match frame {
                    Ok(Message::Text(text)) => text,
                    Ok(Message::Binary(_)) => {
                        reply = Some("binary".into());
                        continue;
                    }
                    // It is answered before it is returned.
                    Ok(Message::Close(_)) => break,
                    Ok(_) => continue,
                    // What broke a rule is told so; a connection that ended is not.
                    Err(error) => {
                        gone = error.kind() != std::io::ErrorKind::InvalidData;
                        break;
                    }
                };
                let mut msg: Value = serde_json::from_str(&text).unwrap_or_default();
                let field = |name: &str| msg[name].as_str().map(str::to_owned);
                let topic = field("topic").filter(|t| !t.is_empty());
                let command = match (msg["type"].as_str(), topic) {
                    (Some("subscribe"), Some(topic)) => {
                        let full = || {
                            let open = inbox.open();
                            open.all.get(&id).is_some_and(|c| {
                                c.topics.len() >= MOST_TOPICS && !c.topics.contains(&topic)
                            })
                        };
                        if topic.len() > LONGEST_TOPIC || full() {
                            reply = Some(json!({"type":"forbidden","error":"forbidden","topic":topic}).to_string());
                            continue;
                        }
                        Command::Subscribe(topic)
                    }
                    (Some("unsubscribe"), Some(topic)) => Command::Unsubscribe(topic),
                    (kind, _) => {
                        // Anything that is not a command comes back word for word.
                        let (Some("signal"), Some(huddle), Some(to)) =
                            (kind, field("huddleId"), field("to"))
                        else {
                            reply = Some(text);
                            continue;
                        };
                        if deployment {
                            continue;
                        }
                        Command::Signal { huddle, to, data: msg["data"].take() }
                    }
                };
                inbox.ask(id, command);
                waiting = true;
            }
        }
    }
    drop(entry);
    if !gone {
        let _ = socket.close().await;
    }
}
