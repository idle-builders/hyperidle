//! A huddle owns a dedicated socket. Subscribe before joining, so a peer's
//! offer cannot fall between reading the roster and starting to listen.
use super::*;
use futures_util::{SinkExt, StreamExt};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async, tungstenite::Message};

type Socket = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

pub struct Channel {
    http: Client,
    base: String,
    key: String,
    user: String,
    thread: String,
    id: String,
    members: Vec<String>,
    socket: Socket,
    active: bool,
    dirty: bool,
    pending: Option<Value>,
}

fn valid_id(value: &str) -> bool {
    !value.is_empty() && value == value.trim() && !value.chars().any(char::is_control)
}

async fn read_frame(socket: &mut Socket) -> Result<Value, Error> {
    loop {
        match socket.next().await {
            Some(Ok(Message::Text(text))) => {
                return serde_json::from_str(&text).map_err(|_| Error::Unavailable);
            }
            Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
            _ => return Err(Error::Unavailable),
        }
    }
}

async fn send(socket: &mut Socket, value: Value) -> Result<(), Error> {
    let data = value.to_string();
    if data.len() > 65536 {
        return Err(Error::Denied);
    }
    tokio::time::timeout(
        Duration::from_secs(5),
        socket.send(Message::Text(data.into())),
    )
    .await
    .map_err(|_| Error::Timeout)?
    .map_err(|_| Error::Unavailable)
}

impl Drop for Channel {
    fn drop(&mut self) {
        if !self.active || self.id.is_empty() {
            return;
        }
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let http = self.http.clone();
            let url = format!("{}/api/actions/adjust_thread", self.base);
            let key = self.key.clone();
            let body = json!({
                "id": self.thread,
                "message": {"id": self.id, "huddle": "leave"}
            });
            handle.spawn(async move {
                let _ = http
                    .post(url)
                    .header("X-API-Key", key)
                    .json(&body)
                    .send()
                    .await;
            });
        }
    }
}

impl Channel {
    pub async fn open(
        base: &str,
        key: &str,
        user: &str,
        thread: &str,
        join: Option<&str>,
    ) -> Result<Self, Error> {
        if address(base)? != base {
            return Err(Error::Address);
        }
        if !valid_key(key)
            || !valid_id(user)
            || !valid_id(thread)
            || join.is_some_and(|id| !valid_id(id))
        {
            return Err(Error::Identity);
        }
        let http = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .timeout(Duration::from_secs(8))
            .build()
            .map_err(|_| Error::Unavailable)?;
        let who = read(
            http.get(format!("{base}/api/health/auth"))
                .header("X-API-Key", key),
        )
        .await?;
        if who["status"] != "ok" || who["userId"] != user {
            return Err(Error::Identity);
        }
        let ticket = read(
            http.post(format!("{base}/api/auth/ws-token"))
                .header("X-API-Key", key)
                .json(&json!({})),
        )
        .await?;
        let mut url = Url::parse(&format!("{base}/api/ws")).map_err(|_| Error::Address)?;
        url.set_scheme(if url.scheme() == "https" { "wss" } else { "ws" })
            .map_err(|_| Error::Address)?;
        url.query_pairs_mut()
            .append_pair("token", required(&ticket, "token")?);
        let socket = tokio::time::timeout(Duration::from_secs(8), async {
            let (mut socket, _) = connect_async(url.as_str())
                .await
                .map_err(|_| Error::Unavailable)?;
            if read_frame(&mut socket).await?["type"] != "connected" {
                return Err(Error::Unavailable);
            }
            let topic = format!("thread:{thread}");
            send(&mut socket, json!({"type":"subscribe","topic":topic})).await?;
            loop {
                let frame = read_frame(&mut socket).await?;
                match frame["type"].as_str() {
                    Some("subscribed") if frame["topic"] == topic => break,
                    Some("forbidden") if frame["topic"] == topic => return Err(Error::Denied),
                    Some("signal" | "signal_denied") => continue,
                    _ => return Err(Error::Unavailable),
                }
            }
            Ok(socket)
        })
        .await
        .map_err(|_| Error::Timeout)??;
        let mut call = Self {
            http,
            base: base.into(),
            key: key.into(),
            user: user.into(),
            thread: thread.into(),
            id: join.unwrap_or_default().into(),
            members: vec![],
            socket,
            active: false,
            dirty: false,
            pending: None,
        };
        if join.is_some() {
            call.adjust("join").await?;
        } else {
            let data = call
                .post(
                    "actions/send_message",
                    json!({"threadId":thread,"huddle":{}}),
                )
                .await?;
            call.id = valid_field(&data["message"], "id")
                .ok_or(Error::Unavailable)?
                .into();
        }
        call.active = true;
        match call.refresh().await {
            Ok(true) => Ok(call),
            Ok(false) => {
                call.active = false;
                Err(Error::Denied)
            }
            Err(err) => {
                if err != Error::Denied {
                    let _ = call.adjust("leave").await;
                }
                call.active = false;
                Err(err)
            }
        }
    }
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn members(&self) -> &[String] {
        &self.members
    }
    async fn post(&self, path: &str, input: Value) -> Result<Value, Error> {
        let request = self.http.post(format!("{}/api/{path}", self.base));
        let request = if path == "actions/send_message" && input["text"].is_string() {
            request.header("X-HyperIdle-Huddle", &self.id)
        } else {
            request
        };
        let res = request
            .header("X-API-Key", &self.key)
            .json(&input)
            .send()
            .await
            .map_err(|err| {
                if err.is_timeout() {
                    Error::Timeout
                } else {
                    Error::Unavailable
                }
            })?;
        match res.status() {
            StatusCode::OK => {
                let mut reply: Value = res.json().await.map_err(|_| Error::Unavailable)?;
                if reply["ok"] != true {
                    return Err(Error::Denied);
                }
                Ok(reply["data"].take())
            }
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN | StatusCode::UNPROCESSABLE_ENTITY => {
                Err(Error::Denied)
            }
            _ => Err(Error::Unavailable),
        }
    }
    async fn adjust(&self, op: &str) -> Result<(), Error> {
        self.post(
            "actions/adjust_thread",
            json!({"id":self.thread,"message":{"id":self.id,"huddle":op}}),
        )
        .await?;
        Ok(())
    }
    async fn refresh(&mut self) -> Result<bool, Error> {
        let data = match self
            .post(
                "reads/read_message",
                json!({"threadId":self.thread,"messageId":self.id}),
            )
            .await
        {
            Ok(data) => data,
            Err(Error::Denied) => {
                self.active = false;
                self.dirty = false;
                self.pending = None;
                self.members.clear();
                return Err(Error::Denied);
            }
            Err(err) => return Err(err),
        };
        let m = &data["message"];
        let h = &m["payload"];
        if m["id"] != self.id
            || m["threadId"] != self.thread
            || m["type"] != "huddle"
            || !m["redactedAt"].is_null()
            || h["redacted"] == true
            || h.get("endedAt") != Some(&Value::Null)
        {
            self.active = false;
            self.members.clear();
            return Ok(false);
        }
        let people = h["people"].as_array().ok_or(Error::Unavailable)?;
        let mut members = Vec::new();
        for p in people {
            if p.get("leftAt") == Some(&Value::Null) {
                let id = valid_field(p, "id").ok_or(Error::Unavailable)?;
                if !members.iter().any(|m| m == id) {
                    members.push(id.to_owned());
                }
            }
        }
        let active = members.iter().any(|m| m == &self.user);
        if active {
            self.members = members;
        } else {
            self.active = false;
            self.members.clear();
        }
        Ok(active)
    }
    pub async fn say(&self, text: &str) -> Result<(), Error> {
        if !self.active || text.trim().is_empty() {
            return Err(Error::Denied);
        }
        self.post(
            "actions/send_message",
            json!({"threadId":self.thread,"text":text}),
        )
        .await
        .map(|_| ())
    }
    pub async fn signal(&mut self, to: &str, data: &Value) -> Result<(), Error> {
        if to == self.user || !self.members.iter().any(|m| m == to) {
            return Err(Error::Denied);
        }
        send(
            &mut self.socket,
            json!({"type":"signal","huddleId":self.id,"to":to,"data":data}),
        )
        .await
    }
    pub async fn leave(mut self) -> Result<(), Error> {
        let res = self.adjust("leave").await;
        if res.is_ok() || res == Err(Error::Denied) {
            self.active = false;
            self.members.clear();
        }
        res
    }
    pub async fn next(&mut self) -> Result<Option<Value>, Error> {
        loop {
            if self.pending.is_some() {
                let alive = self.refresh().await?;
                let frame = self.pending.take().unwrap();
                if !alive {
                    self.dirty = false;
                    return Ok(None);
                }
                let from = valid_field(&frame, "from").ok_or(Error::Unavailable)?;
                if self.members.iter().any(|m| m == from) {
                    return Ok(Some(frame));
                }
                continue;
            }
            if self.dirty {
                let alive = self.refresh().await?;
                self.dirty = false;
                if !alive {
                    return Ok(None);
                }
                return Ok(Some(json!({"type":"roster","members":self.members})));
            }
            let frame = match read_frame(&mut self.socket).await {
                Ok(frame) => frame,
                Err(err) => {
                    self.active = false;
                    self.members.clear();
                    return Err(err);
                }
            };
            match frame["type"].as_str() {
                Some("update") if frame["topic"] == format!("thread:{}", self.thread) => {
                    self.dirty = true;
                }
                Some("signal") if frame["huddleId"] == self.id => {
                    let from = valid_field(&frame, "from").ok_or(Error::Unavailable)?;
                    if from == self.user {
                        continue;
                    }
                    if self.members.iter().any(|m| m == from) {
                        return Ok(Some(frame));
                    }
                    self.pending = Some(frame);
                }
                Some("signal_denied") if frame["huddleId"] == self.id => {
                    self.dirty = true;
                }
                _ => {}
            }
        }
    }
}
