//! The live connections: who is connected, what each follows, and the way out to it.
mod delivery;
mod huddles;
mod presence;
use super::*;
use crate::changes::{CHANNEL, KEYS, Said};
use delivery::{Command, Out, Work};
use hyperidle_http::{
    Place, Request, form_decode,
    websocket::{self, Message, WebSocket},
};
use hyperidle_pg::Client;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::{net::TcpStream, time::Instant};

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
    /// Which run of which copy a row of `presence` is of.
    copy: Arc<str>,
    /// Held while rows of `presence` are written, so that the last state wins.
    writing: Arc<tokio::sync::Mutex<()>>,
    /// One signal is written at a time, so that a flood of large ones leaves room for others.
    signal_writes: Arc<tokio::sync::Mutex<()>>,
}

#[derive(Default)]
struct Open {
    stopping: bool,
    delivering: bool,
    last: u64,
    all: HashMap<u64, Connection>,
    /// The connections of each topic that has any.
    followers: HashMap<Arc<str>, HashSet<u64>>,
    /// Announcements heard and not yet taken for delivery.
    waiting: usize,
    cursors: usize,
}

struct Connection {
    /// Empty for the deployment key.
    actor: String,
    hash: String,
    runner: bool,
    /// The call and the particular join this window can leave.
    huddle: Option<(String, i64)>,
    /// Its key ended: its call is left at once, not as after a lost line.
    revoked: bool,
    topics: HashSet<Arc<str>>,
    /// Bytes currently queued in `out`.
    queued: Arc<AtomicUsize>,
    /// `None` once it is to end.
    out: Option<mpsc::Sender<Out>>,
}

impl Open {
    /// Never waits: a connection that is this far behind is ended unless `drop_if_full` drops
    /// the frame instead (for best-effort peer signals).
    fn push(&mut self, id: u64, out: Out, drop_if_full: bool) {
        if let Some(connection) = self.all.get_mut(&id)
            && let Some(way) = &connection.out
        {
            let bytes = out.bytes();
            if bytes > 0 {
                if connection
                    .queued
                    .load(Ordering::Acquire)
                    .saturating_add(bytes)
                    > MAX_QUEUED_BYTES
                {
                    if !drop_if_full {
                        connection.out = None;
                    }
                    return;
                }
                connection.queued.fetch_add(bytes, Ordering::AcqRel);
            }
            if way.try_send(out).is_err() {
                if bytes > 0 {
                    connection.queued.fetch_sub(bytes, Ordering::AcqRel);
                }
                if !drop_if_full {
                    connection.out = None;
                }
            }
        }
    }

    fn send(&mut self, id: u64, out: Out) {
        self.push(id, out, false);
    }

    fn send_signal(&mut self, id: u64, out: Out) {
        self.push(id, out, true);
    }

    /// Ends a connection whose key no longer holds.
    fn revoke(&mut self, id: u64) {
        if let Some(connection) = self.all.get_mut(&id) {
            connection.revoked = true;
        }
        self.end(id);
    }

    fn end(&mut self, id: u64) {
        if let Some(connection) = self.all.get_mut(&id) {
            connection.out = None;
        }
    }

    fn follow(&mut self, id: u64, topic: String) {
        let Some(connection) = self.all.get_mut(&id) else {
            return;
        };
        if connection.topics.contains(topic.as_str()) {
            return;
        }
        let shared = match self.followers.get_key_value(topic.as_str()) {
            Some((key, _)) => key.clone(),
            None => Arc::from(topic),
        };
        connection.topics.insert(shared.clone());
        self.followers.entry(shared).or_default().insert(id);
    }

    fn unfollow(&mut self, id: u64, topic: &str) {
        if let Some(connection) = self.all.get_mut(&id)
            && connection.topics.remove(topic)
            && let Some(ids) = self.followers.get_mut(topic)
        {
            ids.remove(&id);
            if ids.is_empty() {
                self.followers.remove(topic);
            }
        }
    }

    fn remove(&mut self, id: u64) -> Option<Connection> {
        let connection = self.all.remove(&id)?;
        for topic in &connection.topics {
            if let Some(ids) = self.followers.get_mut(topic.as_ref()) {
                ids.remove(&id);
                if ids.is_empty() {
                    self.followers.remove(topic.as_ref());
                }
            }
        }
        Some(connection)
    }

    fn has_actor(&self, actor: &str) -> bool {
        self.all.values().any(|c| c.actor == actor)
    }

    fn has_runner(&self, actor: &str) -> bool {
        self.all.values().any(|c| c.actor == actor && c.runner)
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
            copy: hyperidle_domain::uuid::v4()
                .expect("the system gives random bytes")
                .into(),
            writing: Arc::default(),
            signal_writes: Arc::default(),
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

    /// Hears what every copy of the server commits, this one too, on a connection of its own.
    /// It listens once this returns. The future ends when that connection breaks or falls silent,
    /// or the schema is no longer the one it listens to.
    pub async fn listening(
        &self,
        db: Client,
        mut heard: mpsc::UnboundedReceiver<String>,
    ) -> Result<impl Future<Output = ()> + Send + 'static, hyperidle_pg::Error> {
        let channel: String = db.query_one(CHANNEL, &[]).await?.try_get(0)?;
        db.execute(&format!("LISTEN {channel}"), &[]).await?;
        // Not the whole inbox: what only listens keeps no other connection open.
        let (open, work) = (self.open.clone(), self.work.clone());
        Ok(async move {
            // A dead line says nothing, so it is asked for something.
            let silent = async {
                loop {
                    tokio::time::sleep(BEAT).await;
                    let answer = tokio::time::timeout(BEAT, db.query_one(CHANNEL, &[])).await;
                    if !matches!(answer, Ok(Ok(row)) if row.try_get::<_, &str>(0).is_ok_and(|now| now == channel))
                    {
                        break;
                    }
                }
            };
            let lost = async {
                while let Some(payload) = heard.recv().await {
                    hear(&open, &work, &payload);
                }
            };
            tokio::select! { () = silent => {} () = lost => {} }
        })
    }

    /// Commits, telling every copy of the server, and wakes event delivery here if there is some.
    pub(super) async fn commit(
        &self,
        tx: hyperidle_pg::Transaction<'_>,
        said: Said,
    ) -> Result<(), hyperidle_pg::Error> {
        let events = said.events;
        said.commit(tx).await?;
        if events {
            self.ready.notify_one();
        }
        Ok(())
    }

    async fn connected(
        &self,
        actor: String,
        hash: String,
        runner: bool,
    ) -> Option<(Entry, mpsc::Receiver<Out>, Arc<AtomicUsize>)> {
        // Another window must wait for the first one's write before relying on it.
        let _writing = self.writing.lock().await;
        // One batch can change every topic before the writer runs, plus one pending answer.
        let (out, queued) = mpsc::channel(TOPIC_CAPACITY + 1);
        let queued_bytes = Arc::new(AtomicUsize::new(0));
        let (id, presence_changed) = {
            let mut open = self.open();
            if open.stopping {
                return None;
            }
            let had_direct = !actor.is_empty() && open.has_actor(&actor);
            let had_runner = !actor.is_empty() && runner && open.has_runner(&actor);
            open.last += 1;
            let id = open.last;
            let connection = Connection {
                actor: actor.clone(),
                hash,
                runner,
                huddle: None,
                revoked: false,
                topics: HashSet::new(),
                queued: queued_bytes.clone(),
                out: Some(out),
            };
            open.all.insert(id, connection);
            let changed = !actor.is_empty() && (!had_direct || (runner && !had_runner));
            (id, changed)
        };
        let inbox = self.clone();
        // Made first: a caller that gives up while this is announced still leaves.
        let entry = Entry { inbox, id };
        if presence_changed && !self.present(&actor).await {
            return None;
        }
        Some((entry, queued, queued_bytes))
    }

    /// Takes a person out of a call now, unless a connection here still states it.
    async fn leave(self, (huddle, join): (String, i64), actor: String) {
        if self.take_out(&huddle, &actor, 0, join).await.is_err() {
            hyperidle_domain::log::warn(
                "server",
                "Could not leave a huddle",
                serde_json::Value::Null,
            )
        }
    }

    fn ask(&self, id: u64, command: Command) {
        let _ = self.work.send(Work::Asked(id, command));
    }
}

/// One announcement, for the task that delivers.
fn hear(open: &Mutex<Open>, work: &mpsc::UnboundedSender<Work>, payload: &str) {
    let mut open = open.lock().unwrap();
    // Without a connection there is nobody to tell.
    if open.all.is_empty() || open.waiting > MOST_WAITING {
        return;
    }
    let heard = if payload == KEYS {
        Work::KeysEnded
    } else if let Ok((id, to, huddle)) = serde_json::from_str::<(i64, String, String)>(payload)
        && !to.contains('\0')
        && !huddle.contains('\0')
    {
        Work::Signal { id, to, huddle }
    } else if let Ok((topic, user, at)) =
        serde_json::from_str::<(String, String, Option<(u64, u64)>)>(payload)
        && !topic.contains('\0')
        && !user.contains('\0')
    {
        // A burst of cursors must never crowd out changes or end connections.
        if open.cursors >= 64 || !open.followers.contains_key(topic.as_str()) {
            return;
        }
        open.cursors += 1;
        let _ = work.send(Work::Cursor { topic, user, at });
        return;
    } else if let Ok((topic, thread, _)) =
        serde_json::from_str::<(String, Option<String>, usize)>(payload)
        // Anyone with a role in the same database can send here. A NUL would fail the
        // question asked for everybody.
        && !topic.contains('\0')
        && !thread.as_ref().is_some_and(|id| id.contains('\0'))
    {
        Work::Changed { topic, thread }
    } else {
        return;
    };
    open.waiting += 1;
    if open.waiting > MOST_WAITING {
        // Delivery is stuck. The clients connect again and read what they missed.
        for connection in open.all.values_mut() {
            connection.out = None;
        }
    }
    let _ = work.send(heard);
}

/// A connection's place among the open ones, given up when it is dropped.
struct Entry {
    inbox: Inbox,
    id: u64,
}

impl Drop for Entry {
    fn drop(&mut self) {
        let (actor, empty, presence_changed, left) = {
            let mut open = self.inbox.open();
            let Some(connection) = open.remove(self.id) else {
                return;
            };
            let Connection {
                actor,
                runner,
                huddle,
                revoked,
                ..
            } = connection;
            let empty = open.all.is_empty();
            let still_here = !actor.is_empty() && open.has_actor(&actor);
            let still_runner = !actor.is_empty() && runner && open.has_runner(&actor);
            let presence_changed = !actor.is_empty() && (!still_here || (runner && !still_runner));
            let left = huddle.filter(|_| revoked);
            (actor, empty, presence_changed, left)
        };
        if empty {
            let _ = self.inbox.work.send(Work::Idle);
        }
        // A drop cannot wait: tasks write what changed.
        if presence_changed {
            let (inbox, actor) = (self.inbox.clone(), actor.clone());
            tokio::spawn(async move {
                let _writing = inbox.writing.lock().await;
                inbox.present(&actor).await;
            });
        }
        if let Some(huddle) = left {
            tokio::spawn(self.inbox.clone().leave(huddle, actor));
        }
    }
}

// What one live connection, which anyone with a key may open, holds at most.
/// A client sends commands and a huddle's setup, of a few kilobytes.
const LARGEST_MESSAGE: usize = 1 << 20;
/// What waits for one that reads too slowly, before it is ended: more than any one signal.
const MAX_QUEUED_BYTES: usize = 2 << 20;
/// Topics of one connection, and the length of one; a window or a runner follows some dozens.
/// None holds a NUL, which PostgreSQL refuses.
const TOPIC_CAPACITY: usize = 4096;
const MOST_TOPICS: usize = if cfg!(test) { 2 } else { TOPIC_CAPACITY };
pub(super) const LONGEST_TOPIC: usize = 512;
/// More announcements than this do not wait for delivery.
const MOST_WAITING: usize = if cfg!(test) { 500 } else { 50_000 };
/// How often the listening connection is asked, and how long it has to answer: a dead one is
/// found within twice this.
const BEAT: Duration = Duration::from_millis(if cfg!(test) { 200 } else { 30_000 });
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
        && !host.is_empty()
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
    if ws.inbox.open().stopping {
        return Response::new(503);
    }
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
    let Some((entry, mut queued, queued_bytes)) =
        inbox.connected(actor.clone(), hash, runner).await
    else {
        return;
    };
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
                let bytes = out.bytes();
                if bytes > 0 {
                    queued_bytes.fetch_sub(bytes, Ordering::AcqRel);
                }
                match out {
                    Out::Frame(frame) => reply = Some(frame.to_string()),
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
                                c.topics.len() >= MOST_TOPICS && !c.topics.contains(topic.as_str())
                            })
                        };
                        if topic.len() > LONGEST_TOPIC || topic.contains('\0') || full() {
                            reply = Some(json!({"type":"forbidden","error":"forbidden","topic":topic}).to_string());
                            continue;
                        }
                        Command::Subscribe(topic)
                    }
                    (Some("unsubscribe"), Some(topic)) => Command::Unsubscribe(topic),
                    // Not answered. A NUL would fail the renewal for everybody.
                    (Some("huddle"), _) => {
                        if runner || deployment {
                            continue;
                        }
                        let huddle = msg["huddleId"]
                            .as_str()
                            .filter(|h| {
                                !h.is_empty() && h.len() <= LONGEST_TOPIC && !h.contains('\0')
                            })
                            .map(str::to_owned);
                        Command::Huddle(huddle)
                    }
                    // Not answered, whatever it says.
                    (Some("cursor"), _) => {
                        let Some(document) = msg["document"].as_str().filter(|d| {
                            !deployment && !d.is_empty() && d.len() <= LONGEST_TOPIC - "typing:".len() && !d.contains('\0')
                        }) else { continue };
                        let at = match (msg.get("version"), msg.get("at")) {
                            (None, None) => None,
                            (Some(v), Some(a)) if v.is_u64() && a.is_u64() => v.as_u64().zip(a.as_u64()),
                            _ => continue,
                        };
                        let topic = format!("typing:{document}");
                        Command::Cursor { topic, at }
                    }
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
                        // Text by now: what waits in the queue takes no more room than it did on
                        // the wire.
                        let frame = (!huddle.contains('\0') && !to.contains('\0')).then(|| {
                            json!({"type":"signal","from":actor,"huddleId":huddle,"data":msg["data"].take()})
                                .to_string()
                                .into()
                        });
                        Command::Signal { huddle, to, frame }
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

#[cfg(test)]
mod tests {
    use super::*;

    async fn inbox() -> Inbox {
        let (db, driver) = hyperidle_pg::connect(&std::env::var("HYPERIDLE_TEST_PG").unwrap())
            .await
            .unwrap();
        tokio::spawn(driver);
        db.batch_execute(
            "CREATE TEMP TABLE presence(copy text, user_id text, runner boolean,
            until timestamptz, PRIMARY KEY(copy,user_id))",
        )
        .await
        .unwrap();
        Inbox::new(Arc::new(tokio::sync::RwLock::new(db)))
    }

    #[tokio::test]
    #[ignore = "requires disposable PostgreSQL"]
    async fn live_batch_keeps_updates_after_subscribe_and_recovers_from_query_failure() {
        let inbox = inbox().await;
        inbox
            .db
            .write()
            .await
            .batch_execute(
                "CREATE TEMP TABLE users(id text, key_hash text);
             INSERT INTO users VALUES ('ada','key')",
            )
            .await
            .unwrap();
        let app = router(inbox.clone(), "deployment", "1").unwrap();
        let (ada, mut rx, _) = inbox
            .connected("ada".into(), "key".into(), false)
            .await
            .unwrap();
        let (other, mut failed, _) = inbox
            .connected("ada".into(), "key".into(), false)
            .await
            .unwrap();
        inbox.open().follow(ada.id, "tasks".into());
        hear(&inbox.open, &inbox.work, r#"["tasks",null,0]"#);
        inbox.ask(ada.id, Command::Subscribe("tasks".into()));
        for _ in 0..70 {
            hear(&inbox.open, &inbox.work, r#"["tasks",null,0]"#);
        }
        // Start only after filling the batch, so scheduling cannot split it.
        delivery::start(&app.ws);
        tokio::time::timeout(Duration::from_secs(5), async {
            assert!(matches!(rx.recv().await, Some(Out::Frame(_))));
            assert!(matches!(rx.recv().await, Some(Out::Answer(Some(_)))));
            assert!(matches!(rx.recv().await, Some(Out::Frame(_))));
            // No threads table. Only the socket asking about it should end.
            inbox.ask(other.id, Command::Subscribe("thread:missing".into()));
            assert!(failed.recv().await.is_none());
            inbox.ask(ada.id, Command::Unsubscribe("tasks".into()));
            assert!(matches!(rx.recv().await, Some(Out::Answer(Some(_)))));
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    #[ignore = "requires disposable PostgreSQL"]
    async fn another_window_waits_for_the_first_presence_write() {
        let inbox = inbox().await;
        let _db = inbox.db.write().await;
        let connect = || inbox.connected("ada".into(), String::new(), false);
        tokio::select! {
            biased;
            _ = connect() => panic!("first window connected before its write"),
            _ = connect() => panic!("second window overtook the write"),
            _ = std::future::ready(()) => {}
        }
        assert!(!inbox.open().has_actor("ada"));
    }

    #[tokio::test]
    #[ignore = "requires disposable PostgreSQL"]
    async fn live_presence_changes_only_for_first_and_last_window_or_runner() {
        let inbox = inbox().await;
        let config: hyperidle_pg::Config =
            std::env::var("HYPERIDLE_TEST_PG").unwrap().parse().unwrap();
        let (listening, driver, heard) = config.connect_listening().await.unwrap();
        tokio::spawn(driver);
        // A schema of its own, so that no other test is heard.
        let schema = "CREATE SCHEMA IF NOT EXISTS presence; SET search_path=presence";
        inbox.db.read().await.batch_execute(schema).await.unwrap();
        inbox
            .db
            .read()
            .await
            .batch_execute(
                "CREATE TEMP TABLE huddle_presence(huddle_id text,user_id text,seen timestamptz,join_id bigint);
                 CREATE TEMP TABLE signals(id bigint,at timestamptz)",
            )
            .await
            .unwrap();
        listening.batch_execute(schema).await.unwrap();
        tokio::spawn(inbox.listening(listening, heard).await.unwrap());
        let _observer = inbox
            .connected(String::new(), String::new(), false)
            .await
            .unwrap();
        let connect = async |runner| {
            inbox
                .connected("ada".into(), String::new(), runner)
                .await
                .unwrap()
        };
        let mut work = inbox.queued.lock().await;
        // Announced by a task, and heard back from the database.
        let mut changed = async || {
            let next = tokio::time::timeout(Duration::from_millis(300), work.recv()).await;
            matches!(next, Ok(Some(Work::Changed {topic, ..})) if topic == "users")
        };
        let window = connect(false).await;
        assert!(changed().await);
        inbox
            .db
            .read()
            .await
            .batch_execute("UPDATE presence SET until=clock_timestamp() WHERE user_id='ada'")
            .await
            .unwrap();
        inbox.beat().await.map_err(|_| ()).unwrap();
        assert!(
            changed().await,
            "renewing an expired row brings Ada back online"
        );
        let other = connect(false).await;
        assert!(!changed().await);
        let runner = connect(true).await;
        assert!(changed().await);
        let second = connect(true).await;
        drop(window);
        drop(runner);
        assert!(!changed().await);
        drop(second);
        assert!(changed().await);
        drop(other);
        assert!(changed().await);
        assert!(!changed().await);
    }

    /// A line that stops carrying says nothing of it: the question asked of it finds out.
    #[tokio::test]
    #[ignore = "requires disposable PostgreSQL"]
    async fn a_listening_connection_that_falls_silent_ends() {
        let inbox = inbox().await;
        let mut config: hyperidle_pg::Config =
            std::env::var("HYPERIDLE_TEST_PG").unwrap().parse().unwrap();
        let [hyperidle_pg::Host::Tcp(host)] = &config.get_hosts()[..] else {
            panic!("one TCP host");
        };
        let server = (host.clone(), config.get_ports()[0]);
        let line = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let relayed = line.local_addr().unwrap().port();
        let dead = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let cut = dead.clone();
        tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let (near, _) = line.accept().await.unwrap();
            let far = TcpStream::connect(server).await.unwrap();
            let (mut near_read, mut near_write) = near.into_split();
            let (mut far_read, mut far_write) = far.into_split();
            let dead = &cut;
            let carry = async |from: &mut tokio::net::tcp::OwnedReadHalf,
                               to: &mut tokio::net::tcp::OwnedWriteHalf| {
                let mut bytes = [0; 4096];
                while let Ok(n @ 1..) = from.read(&mut bytes).await {
                    if !dead.load(Ordering::Acquire) && to.write_all(&bytes[..n]).await.is_err() {
                        break;
                    }
                }
            };
            tokio::join!(
                carry(&mut near_read, &mut far_write),
                carry(&mut far_read, &mut near_write)
            );
        });
        config.host_path("127.0.0.1").port(relayed);
        let (listening, driver, heard) = config.connect_listening().await.unwrap();
        tokio::spawn(driver);
        let mut hearing = tokio::spawn(inbox.listening(listening, heard).await.unwrap());
        let while_it_carries = tokio::time::timeout(BEAT * 4, &mut hearing).await;
        assert!(while_it_carries.is_err());
        dead.store(true, Ordering::Release);
        tokio::time::timeout(BEAT * 4, hearing)
            .await
            .expect("still listening")
            .unwrap();
    }

    #[tokio::test]
    #[ignore = "requires disposable PostgreSQL"]
    async fn a_schema_made_anew_ends_listening() {
        let inbox = inbox().await;
        let config: hyperidle_pg::Config =
            std::env::var("HYPERIDLE_TEST_PG").unwrap().parse().unwrap();
        let (listening, driver, heard) = config.connect_listening().await.unwrap();
        tokio::spawn(driver);
        listening
            .batch_execute("CREATE SCHEMA renewed; SET search_path=renewed")
            .await
            .unwrap();
        let hearing = tokio::spawn(inbox.listening(listening, heard).await.unwrap());
        let db = inbox.db.read().await;
        db.batch_execute("DROP SCHEMA renewed; CREATE SCHEMA renewed")
            .await
            .unwrap();
        tokio::time::timeout(BEAT * 4, hearing)
            .await
            .expect("still listening")
            .unwrap();
        db.batch_execute("DROP SCHEMA renewed").await.unwrap();
    }

    #[tokio::test]
    #[ignore = "requires disposable PostgreSQL"]
    async fn a_flood_that_delivery_cannot_take_ends_the_connections() {
        let inbox = inbox().await;
        let (ada, _rx, _) = inbox
            .connected("ada".into(), "key".into(), false)
            .await
            .unwrap();
        inbox.open().follow(ada.id, "typing:doc".into());
        for _ in 0..=MOST_WAITING {
            hear(&inbox.open, &inbox.work, r#"["typing:doc","ben",[1,2]]"#);
        }
        assert!(inbox.open().all[&ada.id].out.is_some());
        let cursors = inbox.queued.lock().await.len();
        assert!((1..=MOST_WAITING).contains(&cursors));
        for _ in 0..MOST_WAITING {
            hear(&inbox.open, &inbox.work, KEYS);
        }
        assert!(inbox.open().all[&ada.id].out.is_some());
        for _ in 0..MOST_WAITING {
            hear(&inbox.open, &inbox.work, KEYS);
        }
        assert!(inbox.open().all[&ada.id].out.is_none());
        assert_eq!(inbox.queued.lock().await.len(), cursors + MOST_WAITING + 1);
    }

    #[tokio::test]
    #[ignore = "requires disposable PostgreSQL"]
    async fn live_queue_accepts_a_topic_burst_but_limits_large_signals() {
        let inbox = inbox().await;
        let (entry, rx, _) = inbox
            .connected(String::new(), String::new(), false)
            .await
            .unwrap();
        // Delivery can fill a batch before the writer gets its first turn.
        for i in 0..200 {
            inbox.open().send(
                entry.id,
                Out::Frame(format!(r#"{{"type":"update","topic":"task:{i}"}}"#).into()),
            );
        }
        assert!(!rx.is_closed());
        assert_eq!(rx.len(), 200);

        let signal: Arc<str> = "x".repeat(700 * 1024).into();
        for _ in 0..2 {
            inbox.open().send(entry.id, Out::Frame(signal.clone()));
        }
        assert!(!rx.is_closed());
        inbox.open().send(entry.id, Out::Frame(signal));
        assert!(rx.is_closed());
        assert_eq!(rx.len(), 202);
    }
}
