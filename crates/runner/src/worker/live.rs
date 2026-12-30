use crate::Server;
use hyperidle_http::{
    Client, ClientRequest,
    websocket::{self, Message},
};
use hyperidle_storage::keys::AgentRunnerKeyRow;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{runtime::Runtime, sync::Notify, task::JoinHandle};

#[derive(Clone, Copy)]
pub(super) struct Timings {
    pub connect: Duration,
    pub initial_delay: Duration,
    pub max_delay: Duration,
    pub ping: Duration,
}
impl Default for Timings {
    fn default() -> Self {
        Self {
            connect: Duration::from_secs(5),
            initial_delay: Duration::from_secs(1),
            max_delay: Duration::from_secs(30),
            ping: Duration::from_secs(30),
        }
    }
}

/// What the next look is for. Wakes that come before it merge, and none is lost.
#[derive(Default)]
pub(super) struct Due {
    /// Keys, agents and every inbox.
    pub all: bool,
    pub agents: HashSet<String>,
}

pub(super) struct Live {
    pub ready: Arc<Notify>,
    pub due: Arc<Mutex<Due>>,
    timings: Timings,
    sockets: HashMap<String, (String, JoinHandle<()>)>,
}
impl Default for Live {
    fn default() -> Self {
        Self::with_timings(Timings::default())
    }
}
impl Live {
    pub fn with_timings(timings: Timings) -> Self {
        Self {
            ready: Arc::default(),
            due: Arc::default(),
            timings,
            sockets: HashMap::new(),
        }
    }
    pub fn sync(
        &mut self,
        rt: &Runtime,
        addr: impl Into<Server>,
        person: &str,
        keys: &[AgentRunnerKeyRow],
    ) {
        let addr = addr.into();
        let wanted = std::iter::once(("users".to_owned(), person))
            .chain(
                keys.iter()
                    .map(|k| (format!("user:{}", k.agent_id), k.agent_key.as_str())),
            )
            .collect::<HashMap<_, _>>();
        let stale: Vec<String> = self
            .sockets
            .iter()
            .filter_map(|(topic, (key, task))| {
                if wanted.get(topic).copied() == Some(key.as_str()) && !task.is_finished() {
                    None
                } else {
                    Some(topic.clone())
                }
            })
            .collect();
        let mut removed = Vec::with_capacity(stale.len());
        for topic in stale {
            if let Some((_, task)) = self.sockets.remove(&topic) {
                task.abort();
                removed.push(task);
            }
        }
        for task in removed {
            let _ = rt.block_on(task);
        }
        for (topic, key) in wanted {
            if self.sockets.contains_key(&topic) {
                continue;
            }
            let runner_presence = topic == "users";
            let task = rt.spawn(listen(
                addr.clone(),
                key.to_owned(),
                topic.clone(),
                runner_presence,
                self.ready.clone(),
                self.due.clone(),
                self.timings,
            ));
            self.sockets.insert(topic, (key.to_owned(), task));
        }
    }
    #[cfg(test)]
    pub fn has(&self, topic: &str) -> bool {
        self.sockets.contains_key(topic)
    }
    pub fn stop(&mut self, rt: &Runtime) {
        let tasks: Vec<_> = self.sockets.drain().map(|(_, (_, task))| task).collect();
        for task in &tasks {
            task.abort();
        }
        for task in tasks {
            let _ = rt.block_on(task);
        }
    }
}
impl Drop for Live {
    fn drop(&mut self) {
        for (_, task) in self.sockets.values() {
            task.abort();
        }
    }
}

pub(super) enum Mint {
    Token(String),
    Unauthorized,
    Unavailable,
}

pub(super) async fn mint_with(
    client: &Client,
    addr: &Server,
    key: &str,
    agent: Option<&str>,
) -> Mint {
    if !addr.allowed() || key.trim().is_empty() || key.bytes().any(|b| b.is_ascii_control()) {
        return Mint::Unauthorized;
    }
    let request = ClientRequest::post(addr.api("auth/ws-token")).header("X-API-Key", key);
    let response = match client.send(&request).await {
        Ok(response) => response,
        Err(err) => {
            hyperidle_domain::log::warn(
                "runner",
                "ws-token fetch failed; will retry with backoff",
                json!({"agentId": agent, "error": err.to_string()}),
            );
            return Mint::Unavailable;
        }
    };
    let status = response.status();
    match status {
        401 => return Mint::Unauthorized,
        200 => {}
        _ => {
            hyperidle_domain::log::warn(
                "runner",
                "ws-token request failed; will retry with backoff",
                json!({"agentId": agent, "status": status}),
            );
            return Mint::Unavailable;
        }
    }
    let Ok(body) = response.bytes(4096).await else {
        return Mint::Unavailable;
    };
    let Ok(data) = serde_json::from_slice::<Value>(&body) else {
        return Mint::Unavailable;
    };
    let Some(token) = data["token"].as_str().filter(|t| {
        !t.is_empty()
            && t.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~'))
    }) else {
        return Mint::Unavailable;
    };
    Mint::Token(token.to_owned())
}

pub(super) async fn mint(addr: &Server, key: &str, agent: Option<&str>) -> Mint {
    if !addr.allowed() || key.trim().is_empty() || key.bytes().any(|b| b.is_ascii_control()) {
        return Mint::Unauthorized;
    }
    // Straight to the server, a connection each time.
    mint_with(&Client::default(), addr, key, agent).await
}

async fn listen(
    addr: Server,
    key: String,
    topic: String,
    runner_presence: bool,
    ready: Arc<Notify>,
    due: Arc<Mutex<Due>>,
    timings: Timings,
) {
    let agent = topic.strip_prefix("user:");
    // A socket that connected, closed or was refused may have missed anything.
    let all = || {
        due.lock().unwrap().all = true;
        ready.notify_one();
    };
    // An event names its agent; one about people may change what this computer runs.
    let update = || match agent {
        Some(agent) => {
            due.lock().unwrap().agents.insert(agent.to_owned());
            ready.notify_one();
        }
        None => all(),
    };
    let mut delay = timings.initial_delay;
    loop {
        let attempt = async {
            let token = match mint(&addr, &key, agent).await {
                Mint::Token(token) => token,
                Mint::Unauthorized => {
                    all();
                    return None;
                }
                Mint::Unavailable => return None,
            };
            let mut url = addr.ws("ws");
            url.push_str(&format!("?token={token}"));
            if runner_presence {
                url.push_str("&runner=1")
            }
            let mut ws = websocket::connect(&Client::default(), &url).await.ok()?;
            ws.send(Message::Text(
                json!({"type":"subscribe","topic":topic}).to_string(),
            ))
            .await
            .ok()?;
            while let Ok(frame) = ws.receive().await {
                match frame {
                    Message::Text(text) => {
                        let Ok(msg) = serde_json::from_str::<Value>(&text) else {
                            continue;
                        };
                        if msg["topic"] != topic {
                            continue;
                        }
                        match msg["type"].as_str() {
                            Some("subscribed") => return Some(ws),
                            Some("update") => update(),
                            Some("error" | "forbidden") => return None,
                            _ => {}
                        }
                    }
                    Message::Ping(_) => {
                        ws.flush().await.ok()?;
                    }
                    Message::Close(_) => return None,
                    _ => {}
                }
            }
            None
        };
        if let Ok(Some(mut ws)) = tokio::time::timeout(timings.connect, attempt).await {
            delay = timings.initial_delay;
            all();
            let mut ping =
                tokio::time::interval_at(tokio::time::Instant::now() + timings.ping, timings.ping);
            ping.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            let mut awaiting_pong = false;
            loop {
                tokio::select! {
                    frame = ws.receive() => {
                        let Ok(frame) = frame else { break };
                        match frame {
                            Message::Text(text) => {
                                let Ok(msg) = serde_json::from_str::<Value>(&text) else {
                                    continue;
                                };
                                if msg["topic"] != topic {
                                    continue;
                                }
                                match msg["type"].as_str() {
                                    Some("update") => update(),
                                    Some("error" | "forbidden") => break,
                                    _ => {}
                                }
                            }
                            Message::Ping(_) => {
                                if !matches!(
                                    tokio::time::timeout(timings.connect, ws.flush()).await,
                                    Ok(Ok(()))
                                ) {
                                    break;
                                }
                            }
                            Message::Pong(_) => {
                                awaiting_pong = false;
                            }
                            Message::Close(_) => break,
                            _ => {}
                        }
                    }
                    _ = ping.tick() => {
                        if awaiting_pong {
                            break;
                        }
                        if !matches!(
                            tokio::time::timeout(
                                timings.connect,
                                ws.send(Message::Ping(Vec::new())),
                            )
                            .await,
                            Ok(Ok(()))
                        ) {
                            break;
                        }
                        awaiting_pong = true;
                    }
                }
            }
            all();
        }
        tokio::time::sleep(delay).await;
        delay = delay.saturating_mul(2).min(timings.max_delay);
    }
}
