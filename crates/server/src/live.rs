mod huddles;
use super::*;
use crate::tokens::Tokens;
use axum::extract::{
    Query, WebSocketUpgrade,
    rejection::QueryRejection,
    ws::{Message, WebSocket, rejection::WebSocketUpgradeRejection},
};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::sync::broadcast;
use tokio_postgres::Client;

/// One picture of the database, for an answer made of several queries. Dropping it ends it.
pub(super) async fn snapshot(
    db: &mut Client,
) -> Result<tokio_postgres::Transaction<'_>, tokio_postgres::Error> {
    db.build_transaction()
        .isolation_level(tokio_postgres::IsolationLevel::RepeatableRead)
        .read_only(true)
        .start()
        .await
}

#[derive(Clone)]
struct Update(u64, String, Option<Arc<Value>>);

#[derive(Clone)]
pub struct Inbox {
    connections: Arc<Mutex<Connections>>,
    /// The connection that writes.
    pub(super) db: Arc<tokio::sync::RwLock<Client>>,
    /// What answers that change nothing are read on.
    readers: [Arc<tokio::sync::RwLock<Client>>; 2],
    pub(super) ready: Arc<tokio::sync::Notify>,
    signals: broadcast::Sender<Arc<huddles::Signal>>,
    updates: broadcast::Sender<Update>,
    revoked: broadcast::Sender<String>,
    seq: Arc<AtomicU64>,
    tickets: Arc<Mutex<Tokens>>,
}

impl Inbox {
    pub fn new(db: Arc<tokio::sync::RwLock<Client>>) -> Self {
        let limit = |name: &str| {
            std::env::var(name)
                .ok()
                .and_then(|v| v.trim().parse::<usize>().ok())
                .filter(|n| *n > 0)
        };
        let tickets = Tokens::new(
            limit("HYPERIDLE_WS_TOKEN_TTL_MS").unwrap_or(60_000) as u64,
            limit("HYPERIDLE_WS_TOKEN_MAX").unwrap_or(1000),
        );
        Self {
            readers: [db.clone(), db.clone()],
            db,
            ready: Arc::default(),
            signals: broadcast::channel(128).0,
            updates: broadcast::channel(128).0,
            revoked: broadcast::channel(128).0,
            seq: Arc::new(AtomicU64::new(0)),
            connections: Default::default(),
            tickets: Arc::new(Mutex::new(tickets)),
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

    pub(super) fn revoke(&self, hash: &str) {
        let _ = self.revoked.send(hash.to_owned());
    }

    fn publish(&self, topic: String, payload: Option<Arc<Value>>) {
        self.ready.notify_one();
        let seq = self.seq.fetch_add(1, Ordering::AcqRel) + 1;
        let _ = self.updates.send(Update(seq, topic, payload));
    }

    /// Publish a content-free invalidation after the owning transaction commits.
    pub fn changed(&self, topic: String) {
        self.publish(topic, None);
    }

    pub(super) fn inserted(&self, recipient: String, inbox_id: String) {
        self.payload(format!("user:{recipient}"), "inbox", json!({"id":inbox_id}));
    }

    pub(super) fn payload(&self, topic: String, kind: &str, data: Value) {
        let msg = json!({"type":"update","topic":topic,"kind":kind,"data":data});
        self.publish(topic, Some(Arc::new(msg)));
    }

    pub(super) fn thread(&self, mut change: Value) {
        let kind = change["kind"].as_str().unwrap().to_owned();
        self.payload(
            format!("thread:{}", change["objectId"].as_str().unwrap()),
            &kind,
            change.clone(),
        );
        for key in ["before", "after"] {
            if kind == "thread.message" && !change[key].is_null() {
                let mut side = json!({"threadId":change["objectId"],"messageId":change[key]["messageId"],"senderId":change["actor"]});
                if let Some(m) = change[key].get("members") {
                    side["members"] = m.clone()
                }
                change[key] = side;
            } else if let Some(side) = change[key].as_object_mut() {
                side.remove("title");
            }
        }
        self.payload("conversations".into(), &kind, change);
    }

    pub(super) fn document(&self, mut change: Value) {
        let kind = change["kind"].as_str().unwrap().to_owned();
        self.payload(
            format!("document:{}", change["objectId"].as_str().unwrap()),
            &kind,
            change.clone(),
        );
        change["before"] = Value::Null;
        change["after"] = Value::Null;
        self.payload("documents".into(), &kind, change);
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
}
fn millis() -> u64 {
    (hyperidle_domain::dates::unix_nanos(std::time::SystemTime::now()) / 1_000_000) as u64
}

pub(super) async fn issue(
    State(ws): State<Workspace>,
    Extension(AuthenticatedUser(id, hash)): Extension<AuthenticatedUser>,
) -> Result<Json<Value>, Failure> {
    let (token, expires) = ws
        .inbox
        .tickets
        .lock()
        .map_err(|_| crate::unexpected("ws ticket store lock poisoned"))?
        .issue(json!([id, hash]).to_string(), millis())
        .map_err(crate::internal)?;
    Ok(Json(json!({"token":token,"expiresAt":expires})))
}

pub(super) async fn upgrade(
    State(ws): State<Workspace>,
    OriginalUri(uri): OriginalUri,
    query: Result<Query<Vec<(String, String)>>, QueryRejection>,
    upgrade: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Result<Response, Failure> {
    let path = uri.path();
    let rejected = || {
        (ws.log)(&format_auth_log(
            &now(),
            "WARN",
            "rejected request: invalid or missing token",
            json!({"method":"GET","path":path}),
        ));
        (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error":"Missing or invalid token","code":"UNAUTHORIZED"})),
        )
    };
    let Query(params) = query.map_err(|_| rejected())?;
    let param = |name: &str| {
        params
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    };
    let token = param("token")
        .filter(|t| !t.is_empty())
        .ok_or_else(rejected)?;
    let binding = ws
        .inbox
        .tickets
        .lock()
        .map_err(|_| crate::unexpected("ws ticket store lock poisoned"))?
        .consume(token, millis())
        .ok_or_else(rejected)?;
    let (actor, hash): (String, String) = serde_json::from_str(&binding).map_err(|_| rejected())?;
    let revoked = (!actor.is_empty()).then(|| ws.inbox.revoked.subscribe());
    if !actor.is_empty() {
        let ok = check_access(&ws, &actor, &hash).await.map_err(|error| {
            ws.log_db_unavailable(&Method::GET, path);
            crate::internal(error)
        })?;
        if !ok {
            return Err(rejected());
        }
    }
    let upgrade = upgrade.map_err(|_| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"WebSocket upgrade required"})),
        )
    })?;
    let runner = param("runner") == Some("1");
    Ok(upgrade.on_upgrade(move |socket| serve(socket, ws, actor, hash, runner, revoked)))
}

async fn serve(
    mut socket: WebSocket,
    ws: Workspace,
    actor: String,
    hash: String,
    runner: bool,
    mut revoked: Option<broadcast::Receiver<String>>,
) {
    if revoked.as_ref().is_some_and(|rx| !rx.is_empty())
        && !check_access(&ws, &actor, &hash).await.unwrap_or(false)
    {
        let _ = socket.send(Message::Close(None)).await;
        return;
    }
    let inbox = &ws.inbox;
    let _presence = inbox.connected(&actor, runner);
    let mut signals = (!actor.is_empty()).then(|| inbox.signals.subscribe());
    let mut events: Option<broadcast::Receiver<Update>> = None;
    let mut subscribed = std::collections::HashMap::<String, u64>::new();
    let mut reply = Some(json!({"type":"connected"}).to_string());
    loop {
        if subscribed.is_empty() {
            events = None;
        }
        if let Some(text) = reply.take()
            && socket.send(Message::Text(text.into())).await.is_err()
        {
            break;
        }
        tokio::select! {
            revoked_hash = async {
                match &mut revoked {
                    Some(rx) => rx.recv().await,
                    None => std::future::pending().await,
                }
            } => match revoked_hash {
                Ok(revoked_hash) if revoked_hash == hash => break,
                Ok(_) => {}
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    if !check_access(&ws, &actor, &hash).await.unwrap_or(false) {
                        break;
                    }
                }
                Err(broadcast::error::RecvError::Closed) => break,
            },
            frame = socket.recv() => {
                let text = match frame {
                    Some(Ok(Message::Text(text))) => text,
                    Some(Ok(Message::Binary(_))) => {
                        reply = Some("binary".into());
                        continue;
                    }
                    // After a Close the next read answers it and ends.
                    None | Some(Err(_)) => break,
                    _ => continue,
                };
                let msg: Value = serde_json::from_str(&text).unwrap_or_default();
                let topic = msg["topic"].as_str().filter(|t| !t.is_empty());
                if topic.is_some()
                    && matches!(msg["type"].as_str(), Some("subscribe" | "unsubscribe"))
                    && !actor.is_empty()
                    && !check_access(&ws, &actor, &hash).await.unwrap_or(false)
                {
                    break;
                }
                match (msg["type"].as_str(), topic) {
                    (Some("subscribe"), Some(requested)) => {
                        match crate::visibility::topic(&*inbox.reader().await, &actor, requested).await {
                            Ok(true) => {
                                events.get_or_insert_with(|| inbox.updates.subscribe());
                                subscribed.entry(requested.to_owned()).or_insert(inbox.seq.load(Ordering::Acquire));
                                reply = Some(json!({"type":"subscribed","topic":requested}).to_string());
                            }
                            Ok(false) => {
                                subscribed.remove(requested);
                                reply = Some(json!({"type":"forbidden","error":"forbidden","topic":requested}).to_string());
                            }
                            Err(_) => break,
                        }
                    }
                    (Some("unsubscribe"), Some(requested)) => {
                        subscribed.remove(requested);
                        reply = Some(json!({"type":"unsubscribed","topic":requested}).to_string());
                    }
                    (kind, _) => {
                        // Anything that is not a command comes back word for word.
                        let (Some("signal"), Some(id), Some(to)) =
                            (kind, msg["huddleId"].as_str(), msg["to"].as_str())
                        else {
                            reply = Some(text.to_string());
                            continue;
                        };
                        if actor.is_empty() {
                            continue;
                        }
                        if !check_access(&ws, &actor, &hash).await.unwrap_or(false) {
                            break;
                        }
                        let allowed = if id.is_empty() || to.is_empty() {
                            Ok(false)
                        } else {
                            huddles::allowed(inbox, id, &actor, to).await
                        };
                        match allowed {
                            Ok(true) => {
                                let frame = json!({"type":"signal","from":actor,"huddleId":id,"data":msg["data"]});
                                let _ = inbox.signals.send(Arc::new(huddles::Signal {
                                    from: actor.clone(),
                                    to: to.into(),
                                    huddle_id: id.into(),
                                    frame,
                                }));
                            }
                            Ok(false) => reply = Some(json!({"type":"signal_denied","huddleId":id}).to_string()),
                            Err(_) => break,
                        }
                    }
                }
            }
            signal = async {
                match &mut signals {
                    Some(rx) => rx.recv().await,
                    None => std::future::pending().await,
                }
            } => {
                let signal = match signal {
                    Ok(signal) => signal,
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                };
                if actor != signal.to {
                    continue;
                }
                if !check_access(&ws, &actor, &hash).await.unwrap_or(false) {
                    break;
                }
                match huddles::allowed(
                    inbox,
                    &signal.huddle_id,
                    &signal.from,
                    &actor,
                )
                .await
                {
                    Ok(true) => reply = Some(signal.frame.to_string()),
                    Ok(false) => {}
                    Err(_) => break,
                }
            }
            event = async {
                match &mut events {
                    Some(rx) => rx.recv().await,
                    None => std::future::pending().await,
                }
            } => {
                // On lag, reconnect and reload all topics instead of guessing which changed.
                let Ok(Update(seq, topic, payload)) = event else { break };
                if subscribed.get(&topic).is_none_or(|&since| seq <= since) { continue }
                if !check_access(&ws, &actor, &hash).await.unwrap_or(false) { break }
                match crate::visibility::topic(&*inbox.reader().await, &actor, &topic).await {
                    Ok(true) => {}
                    Ok(false) => {
                        subscribed.remove(&topic);
                        reply = Some(json!({"type":"update","topic":topic}).to_string());
                        continue;
                    }
                    Err(_) => break,
                }
                if let Some(frame) = &payload
                    && (topic == "conversations" || topic.starts_with("task:"))
                    && frame["data"]["object"] == "thread"
                {
                    let Some(id) = frame["data"]["objectId"].as_str() else { continue };
                    // Skipping one private discussion must not drop the global subscription.
                    let sql = format!("SELECT 1 FROM threads t WHERE t.id=$2 AND
                        (t.host_kind <> 'document' OR EXISTS (
                          SELECT FROM documents d WHERE d.id=t.host_id AND {}))",
                          crate::document_rows::VISIBLE);
                    match inbox.reader().await.query_opt(&sql, &[&actor,&id]).await {
                        Ok(Some(_)) => {}
                        Ok(None) => continue,
                        Err(_) => break,
                    }
                }
                reply = Some(match payload {
                    Some(data) => data.to_string(),
                    None => json!({"type":"update","topic":topic}).to_string(),
                });
            }
        }
    }
    drop(_presence);
    let _ = socket.send(Message::Close(None)).await;
}

async fn check_access(
    ws: &Workspace,
    actor: &str,
    hash: &str,
) -> Result<bool, tokio_postgres::Error> {
    Ok(ws.holder(hash).await?.map(|(id, _)| id).as_deref() == Some(actor))
}
type Connections = std::collections::HashMap<String, (usize, usize)>;

struct Presence<'a> {
    inbox: &'a Inbox,
    actor: &'a str,
    runner: bool,
}

impl Drop for Presence<'_> {
    fn drop(&mut self) {
        let mut clients = self.inbox.connections.lock().unwrap();
        if let Some((all, runners)) = clients.get_mut(self.actor) {
            *all -= 1;
            *runners -= usize::from(self.runner);
            if *all == 0 {
                clients.remove(self.actor);
                let inbox = self.inbox.clone();
                let actor = self.actor.to_owned();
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
        drop(clients);
        self.inbox.changed("users".into());
    }
}

impl Inbox {
    fn connected<'a>(&'a self, actor: &'a str, runner: bool) -> Option<Presence<'a>> {
        if actor.is_empty() {
            return None;
        }
        let mut clients = self.connections.lock().unwrap();
        let (all, runners) = clients.entry(actor.into()).or_default();
        *all += 1;
        *runners += usize::from(runner);
        drop(clients);
        self.changed("users".into());
        Some(Presence {
            inbox: self,
            actor,
            runner,
        })
    }

    pub(super) fn add_presence(&self, rows: &mut [Value]) {
        let clients = self.connections.lock().unwrap();
        for row in rows {
            let direct = row["id"]
                .as_str()
                .is_some_and(|id| clients.contains_key(id));
            let owned_run = row["run"] == true
                && row["ownerUserId"]
                    .as_str()
                    .and_then(|id| clients.get(id))
                    .is_some_and(|(_, n)| *n > 0);
            row["runnerConnected"] = json!(direct || owned_run);
        }
    }
}
