use super::*;
use crate::tokens::Tokens;
use axum::extract::{
    Query, WebSocketUpgrade,
    rejection::QueryRejection,
    ws::{Message, WebSocket, rejection::WebSocketUpgradeRejection},
};
use std::sync::Mutex;
use tokio::sync::broadcast::{self, error::RecvError};
use tokio_postgres::Client;

#[derive(Clone)]
struct Update {
    recipient: String,
    inbox_id: Option<String>,
}

#[derive(Clone)]
pub struct Inbox {
    pub(super) db: Arc<Client>,
    updates: broadcast::Sender<Update>,
    tickets: Arc<Mutex<Tokens>>,
}

impl Inbox {
    pub fn new(db: Arc<Client>) -> Self {
        let limit = |name: &str| {
            std::env::var(name)
                .ok()
                .and_then(|v| v.parse::<usize>().ok())
                .filter(|n| *n > 0)
        };
        let tickets = Tokens::new(
            limit("HYPERIDLE_WS_TOKEN_TTL_MS").unwrap_or(60_000) as u64,
            limit("HYPERIDLE_WS_TOKEN_MAX").unwrap_or(1000),
        );
        Self {
            db,
            updates: broadcast::channel(128).0,
            tickets: Arc::new(Mutex::new(tickets)),
        }
    }

    pub(super) fn inserted(&self, recipient: String, inbox_id: String) {
        let _ = self.updates.send(Update {
            recipient,
            inbox_id: Some(inbox_id),
        });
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
            .execute(
                "UPDATE inbox SET read_at=$1,seen_at=$1 WHERE user_id=$2 AND id=ANY($3)",
                &[&now(), &recipient, &ids],
            )
            .await?;
        if count > 0 {
            let _ = self.updates.send(Update {
                recipient: recipient.to_owned(),
                inbox_id: None,
            });
        }
        Ok(count)
    }
}
fn millis() -> u64 {
    (OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as u64
}

pub(super) async fn issue(
    State(ws): State<Workspace>,
    Extension(AuthenticatedUser(id, hash)): Extension<AuthenticatedUser>,
) -> Result<Json<Value>, Failure> {
    let (token, expires) = ws
        .inbox
        .tickets
        .lock()
        .map_err(|_| unavailable())?
        .issue(json!([id, hash]).to_string(), millis())
        .map_err(|_| unavailable())?;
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
            &Method::GET,
            path,
        ));
        (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error":"Missing or invalid token","code":"UNAUTHORIZED"})),
        )
    };
    let Query(params) = query.map_err(|_| rejected())?;
    let mut tokens = params
        .iter()
        .filter(|(k, _)| k == "token")
        .map(|(_, v)| v.as_str());
    let token = tokens
        .next()
        .filter(|t| !t.is_empty() && tokens.next().is_none())
        .ok_or_else(rejected)?;
    let binding = ws
        .inbox
        .tickets
        .lock()
        .map_err(|_| unavailable())?
        .consume(token, millis())
        .ok_or_else(rejected)?;
    let (actor, hash): (String, String) = serde_json::from_str(&binding).map_err(|_| rejected())?;
    if !actor.is_empty() {
        let ok = check_access(&ws.inbox, &actor, &hash).await.map_err(|_| {
            ws.log_db_unavailable(&Method::GET, path);
            unavailable()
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
    Ok(upgrade.on_upgrade(move |socket| serve(socket, ws.inbox, actor, hash)))
}

async fn serve(mut socket: WebSocket, inbox: Inbox, actor: String, hash: String) {
    let mut events: Option<broadcast::Receiver<Update>> = None;
    let topic = format!("user:{actor}");
    let mut reply = json!({"type":"connected"});
    loop {
        if !reply.is_null()
            && socket
                .send(Message::Text(reply.to_string().into()))
                .await
                .is_err()
        {
            break;
        }
        reply = Value::Null;
        tokio::select! {
            frame = socket.recv() => {
                let text = match frame {
                    Some(Ok(Message::Text(text))) => text,
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                    _ => continue,
                };
                let Ok(msg) = serde_json::from_str::<Value>(&text) else { continue };
                let Some(requested) = msg["topic"].as_str().filter(|t| !t.is_empty()) else { continue };
                match msg["type"].as_str() {
                    Some("subscribe") => {
                        if !actor.is_empty() && !check_access(&inbox, &actor, &hash).await.unwrap_or(false) {
                            break;
                        }
                        if !actor.is_empty() && requested == topic {
                            events.get_or_insert_with(|| inbox.updates.subscribe());
                            reply = json!({"type":"subscribed","topic":topic});
                        } else {
                            reply = json!({"type":"forbidden","error":"forbidden","topic":requested});
                        }
                    }
                    Some("unsubscribe") => {
                        if !actor.is_empty() && !check_access(&inbox, &actor, &hash).await.unwrap_or(false) {
                            break;
                        }
                        if requested == topic {
                            events = None;
                        }
                        reply = json!({"type":"unsubscribed","topic":requested});
                    }
                    _ => {}
                }
            }
            event = async {
                match &mut events {
                    Some(rx) => rx.recv().await,
                    None => std::future::pending().await,
                }
            } => {
                let inbox_id = match event {
                    Ok(update) if update.recipient != actor => continue,
                    Ok(update) => update.inbox_id,
                    Err(RecvError::Lagged(_)) => None,
                    Err(RecvError::Closed) => break,
                };
                if !check_access(&inbox, &actor, &hash).await.unwrap_or(false) {
                    break;
                }
                reply = match inbox_id {
                    Some(id) => json!({"type":"update","topic":topic,"kind":"inbox","data":{"id":id}}),
                    None => json!({"type":"update","topic":topic}),
                };
            }
        }
    }
    let _ = socket.send(Message::Close(None)).await;
}

async fn check_access(
    inbox: &Inbox,
    actor: &str,
    hash: &str,
) -> Result<bool, tokio_postgres::Error> {
    Ok(inbox
        .db
        .query_opt(
            "SELECT 1 FROM users WHERE id=$1 AND key_hash=$2",
            &[&actor, &hash],
        )
        .await?
        .is_some())
}
