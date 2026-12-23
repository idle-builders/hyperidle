use futures_util::{SinkExt, StreamExt};
use hyperidle_storage::keys::AgentRunnerKeyRow;
use serde_json::{Value, json};
use std::{collections::HashMap, net::SocketAddr, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    runtime::Runtime,
    sync::Notify,
    task::JoinHandle,
};
use tokio_tungstenite::{client_async, tungstenite::Message};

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

pub(super) struct Live {
    pub ready: Arc<Notify>,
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
            timings,
            sockets: HashMap::new(),
        }
    }
    pub fn sync(
        &mut self,
        rt: &Runtime,
        addr: SocketAddr,
        person: &str,
        keys: &[AgentRunnerKeyRow],
    ) {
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
                addr,
                key.to_owned(),
                topic.clone(),
                runner_presence,
                self.ready.clone(),
                self.timings,
            ));
            self.sockets.insert(topic, (key.to_owned(), task));
        }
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

enum Mint {
    Token(String),
    Unauthorized,
    Unavailable,
}

fn decode_chunked(mut src: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let end = src.windows(2).position(|w| w == b"\r\n")?;
        let line = std::str::from_utf8(&src[..end]).ok()?;
        let size = usize::from_str_radix(line.split(';').next()?.trim(), 16).ok()?;
        src = &src[end + 2..];
        if size == 0 {
            return Some(out);
        }
        if out.len().checked_add(size)? > 4096
            || src.len() < size + 2
            || &src[size..size + 2] != b"\r\n"
        {
            return None;
        }
        out.extend_from_slice(&src[..size]);
        src = &src[size + 2..];
    }
}

async fn mint(addr: SocketAddr, key: &str) -> Mint {
    if !addr.ip().is_loopback()
        || key.trim().is_empty()
        || key.bytes().any(|b| b.is_ascii_control())
    {
        return Mint::Unauthorized;
    }
    let Ok(mut stream) = TcpStream::connect(addr).await else {
        return Mint::Unavailable;
    };
    let req = format!(
        "POST /api/auth/ws-token HTTP/1.1\r\nHost: {addr}\r\nX-API-Key: {key}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    );
    if stream.write_all(req.as_bytes()).await.is_err() {
        return Mint::Unavailable;
    }
    let mut raw = Vec::new();
    let mut buf = [0u8; 1024];
    let mut header_end = None;
    let mut content_len = None;
    loop {
        let Ok(n) = stream.read(&mut buf).await else {
            return Mint::Unavailable;
        };
        if n == 0 {
            break;
        }
        let room = 8192usize.saturating_sub(raw.len());
        if room == 0 {
            return Mint::Unavailable;
        }
        raw.extend_from_slice(&buf[..n.min(room)]);
        if header_end.is_none()
            && let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n")
        {
            header_end = Some(pos + 4);
            if let Ok(head) = std::str::from_utf8(&raw[..pos]) {
                for line in head.lines().skip(1) {
                    if let Some((name, val)) = line.split_once(':')
                        && name.trim().eq_ignore_ascii_case("content-length")
                    {
                        content_len = val.trim().parse::<usize>().ok();
                    }
                }
            }
        }
        if let (Some(end), Some(len)) = (header_end, content_len) {
            if len > 4096 {
                return Mint::Unavailable;
            }
            if raw.len() >= end + len {
                break;
            }
        }
    }
    let Some(end) = header_end else {
        return Mint::Unavailable;
    };
    let Ok(head) = std::str::from_utf8(&raw[..end - 4]) else {
        return Mint::Unavailable;
    };
    let mut lines = head.lines();
    let status = lines
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok());
    match status {
        Some(401) => return Mint::Unauthorized,
        Some(200) => {}
        _ => return Mint::Unavailable,
    }
    let chunked = lines.any(|line| {
        line.split_once(':').is_some_and(|(name, val)| {
            name.trim().eq_ignore_ascii_case("transfer-encoding")
                && val.to_ascii_lowercase().contains("chunked")
        })
    });
    let raw_body = &raw[end..];
    let decoded;
    let body = if let Some(len) = content_len {
        if raw_body.len() < len {
            return Mint::Unavailable;
        }
        &raw_body[..len]
    } else if chunked {
        let Some(bytes) = decode_chunked(raw_body) else {
            return Mint::Unavailable;
        };
        decoded = bytes;
        &decoded
    } else {
        if raw_body.len() > 4096 {
            return Mint::Unavailable;
        }
        raw_body
    };
    let Ok(data) = serde_json::from_slice::<Value>(body) else {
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

async fn listen(
    addr: SocketAddr,
    key: String,
    topic: String,
    runner_presence: bool,
    ready: Arc<Notify>,
    timings: Timings,
) {
    let mut delay = timings.initial_delay;
    loop {
        let attempt = async {
            let token = match mint(addr, &key).await {
                Mint::Token(token) => token,
                Mint::Unauthorized => {
                    ready.notify_one();
                    return None;
                }
                Mint::Unavailable => return None,
            };
            let tcp = TcpStream::connect(addr).await.ok()?;
            let url = if runner_presence {
                format!("ws://{addr}/api/ws?token={token}&runner=1")
            } else {
                format!("ws://{addr}/api/ws?token={token}")
            };
            let (mut ws, _) = client_async(url, tcp).await.ok()?;
            ws.send(Message::text(
                json!({"type":"subscribe","topic":topic}).to_string(),
            ))
            .await
            .ok()?;
            while let Some(Ok(frame)) = ws.next().await {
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
                            Some("update") => ready.notify_one(),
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
            ready.notify_one();
            let mut ping =
                tokio::time::interval_at(tokio::time::Instant::now() + timings.ping, timings.ping);
            ping.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            let mut awaiting_pong = false;
            loop {
                tokio::select! {
                    frame = ws.next() => {
                        let Some(Ok(frame)) = frame else { break };
                        match frame {
                            Message::Text(text) => {
                                let Ok(msg) = serde_json::from_str::<Value>(&text) else {
                                    continue;
                                };
                                if msg["topic"] != topic {
                                    continue;
                                }
                                match msg["type"].as_str() {
                                    Some("update") => ready.notify_one(),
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
                                ws.send(Message::Ping(Default::default())),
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
            ready.notify_one();
        }
        tokio::time::sleep(delay).await;
        delay = delay.saturating_mul(2).min(timings.max_delay);
    }
}
