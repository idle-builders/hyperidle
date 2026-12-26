//! A huddle's calls to the workspace. Its peers' signals and its thread's changes come over the
//! app's one live connection, which hands them in here.
use super::*;
use tokio::sync::mpsc::UnboundedReceiver;

pub struct Channel {
    http: Client,
    base: String,
    key: String,
    user: String,
    thread: String,
    id: String,
    members: Vec<String>,
    heard: UnboundedReceiver<Value>,
    active: bool,
    dirty: bool,
    pending: Option<Value>,
}

fn valid_id(value: &str) -> bool {
    !value.is_empty() && value == value.trim() && !value.chars().any(char::is_control)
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
        heard: UnboundedReceiver<Value>,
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
        let mut call = Self {
            http,
            base: base.into(),
            key: key.into(),
            user: user.into(),
            thread: thread.into(),
            id: join.unwrap_or_default().into(),
            members: vec![],
            heard,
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
    /// The frame that carries a signal to a peer in this huddle.
    pub fn signal(&self, to: &str, data: &Value) -> Result<Value, Error> {
        if to == self.user || !self.members.iter().any(|m| m == to) {
            return Err(Error::Denied);
        }
        let frame = json!({"type":"signal","huddleId":self.id,"to":to,"data":data});
        if frame.to_string().len() > 65536 {
            return Err(Error::Denied);
        }
        Ok(frame)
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
            let Some(frame) = self.heard.recv().await else {
                self.active = false;
                self.members.clear();
                return Err(Error::Unavailable);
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
