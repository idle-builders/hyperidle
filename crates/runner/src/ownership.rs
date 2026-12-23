//! One blocking ownership loop per local runner database.
use hyperidle_storage::keys::*;
use postgres::Client;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    net::SocketAddr,
    time::Duration,
};
use tokio_util::sync::CancellationToken;
#[derive(Debug)]
pub enum Error {
    Storage(postgres::Error),
    Unavailable,
    Refused,
}
impl From<postgres::Error> for Error {
    fn from(e: postgres::Error) -> Self {
        Self::Storage(e)
    }
}
type Result<T> = std::result::Result<T, Error>;
pub struct Owner {
    db: Client,
    addr: SocketAddr,
    http: ureq::Agent,
    person: String,
    active: HashMap<String, CancellationToken>,
}
impl Drop for Owner {
    fn drop(&mut self) {
        for token in self.active.values() {
            token.cancel()
        }
    }
}
fn now(db: &mut Client) -> Result<String> {
    Ok(db.query_one("SELECT to_char(clock_timestamp() AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')",&[])?.try_get(0)?)
}
fn may_hold(agent: &Value, person_id: &str, person_teams: &HashSet<&str>) -> bool {
    if agent["kind"] != "ai" || agent["role"] == "system" || agent["id"] == "system:propagation" {
        return false;
    }
    if !matches!(agent["status"].as_str(), Some("active" | "idle")) {
        return false;
    }
    if agent["ownerUserId"].as_str() == Some(person_id) {
        return true;
    }
    agent["ownerUserId"].is_null()
        && agent["teams"].as_array().is_some_and(|teams| {
            teams.iter().any(|team| {
                team["id"]
                    .as_str()
                    .is_some_and(|id| person_teams.contains(id))
                    && team["defaultRunnerId"].as_str() == Some(person_id)
            })
        })
}
impl Owner {
    pub fn new(mut db: Client, addr: SocketAddr, person: &str) -> Result<Self> {
        if !addr.ip().is_loopback()
            || person.trim().is_empty()
            || person.bytes().any(|b| b.is_ascii_control())
        {
            return Err(Error::Refused);
        }
        let http = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .max_redirects(0)
            .proxy(None)
            .timeout_global(Some(Duration::from_secs(10)))
            .build()
            .new_agent();
        let active = load_held_agent_runner_keys(&mut db)?
            .into_iter()
            .map(|r| (r.agent_id, CancellationToken::new()))
            .collect();
        let mut owner = Self {
            db,
            addr,
            http,
            person: person.into(),
            active,
        };
        owner.check()?;
        Ok(owner)
    }
    pub fn cancellation(&self, id: &str) -> Option<CancellationToken> {
        self.active.get(id).map(CancellationToken::child_token)
    }
    fn post(&self, path: &str, body: Value) -> Result<Value> {
        let mut res = self
            .http
            .post(format!("http://{}/api/{path}", self.addr))
            .header("X-API-Key", &self.person)
            .header("Content-Type", "application/json")
            .send(body.to_string().as_str())
            .map_err(|_| Error::Unavailable)?;
        match res.status().as_u16() {
            200 => {}
            400 | 401 | 403 | 422 => return Err(Error::Refused),
            _ => return Err(Error::Unavailable),
        }
        let bytes = res
            .body_mut()
            .with_config()
            .limit(16 * 1024 * 1024)
            .read_to_vec()
            .map_err(|_| Error::Unavailable)?;
        let mut reply: Value = serde_json::from_slice(&bytes).map_err(|_| Error::Unavailable)?;
        if reply["ok"] != true {
            return Err(Error::Unavailable);
        }
        Ok(reply["data"].take())
    }
    fn install(&mut self, id: &str, key: &str) -> Result<()> {
        if id.is_empty() || key.is_empty() {
            return Err(Error::Unavailable);
        }
        let at = now(&mut self.db)?;
        persist_agent_runner_key(&mut self.db, id, key, &at)?;
        if let Some(old) = self.active.insert(id.into(), CancellationToken::new()) {
            old.cancel()
        }
        Ok(())
    }
    pub fn claim(&mut self, id: &str) -> Result<bool> {
        let reply = self.post("runner/claim", json!({"id":id}))?;
        match reply.get("key") {
            Some(Value::Null) => Ok(false),
            Some(Value::String(key)) => {
                self.install(id, key)?;
                Ok(true)
            }
            _ => Err(Error::Unavailable),
        }
    }
    pub fn take(&mut self, id: &str) -> Result<()> {
        let reply = self.post("actions/edit_user", json!({"id":id,"key":"new"}))?;
        self.install(id, reply["key"].as_str().ok_or(Error::Refused)?)
    }
    pub fn discover(&mut self) -> Result<()> {
        let me = self.post("actions/open_user", json!({}))?;
        let Some(person) = me["user"].as_object() else {
            return Err(Error::Refused);
        };
        if person.get("kind").and_then(Value::as_str) != Some("human") {
            return Err(Error::Refused);
        }
        let person_id = person
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .ok_or(Error::Unavailable)?;
        let person_teams = person
            .get("teams")
            .and_then(Value::as_array)
            .ok_or(Error::Unavailable)?
            .iter()
            .map(|team| team["id"].as_str().ok_or(Error::Unavailable))
            .collect::<Result<HashSet<_>>>()?;
        let agents = self.post("actions/search_users", json!({"kind":"ai","runs":true}))?;
        for agent in agents.as_array().ok_or(Error::Unavailable)? {
            let id = agent["id"].as_str().ok_or(Error::Unavailable)?;
            if agent["hasKey"] == false
                && !self.active.contains_key(id)
                && may_hold(agent, person_id, &person_teams)
            {
                self.claim(id)?;
            }
        }
        Ok(())
    }
    pub fn check(&mut self) -> Result<()> {
        for row in load_held_agent_runner_keys(&mut self.db)? {
            if row.agent_id.is_empty()
                || row.agent_key.trim().is_empty()
                || row.agent_key.bytes().any(|b| b.is_ascii_control())
            {
                return Err(Error::Refused);
            }
            let mut res = self
                .http
                .get(format!("http://{}/api/health/auth", self.addr))
                .header("X-API-Key", &row.agent_key)
                .call()
                .map_err(|_| Error::Unavailable)?;
            match res.status().as_u16() {
                401 => {
                    self.rejected(&row.agent_id, &row.agent_key)?;
                }
                200 => {
                    let body = res
                        .body_mut()
                        .with_config()
                        .limit(4096)
                        .read_to_vec()
                        .map_err(|_| Error::Unavailable)?;
                    let v: Value = serde_json::from_slice(&body).map_err(|_| Error::Unavailable)?;
                    if v["userId"].as_str() != Some(row.agent_id.as_str()) {
                        return Err(Error::Refused);
                    }
                }
                _ => return Err(Error::Unavailable),
            }
        }
        Ok(())
    }
    pub fn rejected(&mut self, id: &str, key: &str) -> Result<bool> {
        let at = now(&mut self.db)?;
        let mut tx = self.db.transaction()?;
        if !mark_agent_runner_key_moved_away(&mut tx, id, key, &at)? {
            tx.rollback()?;
            return Ok(false);
        }
        tx.execute("UPDATE agent_session_requests SET status='cancelled',claim_token=NULL,claim_expires_at=NULL,claimed_by=NULL,claimed_at=NULL,updated_at=$2 WHERE agent_id=$1 AND status IN ('pending','claimed')",&[&id,&at])?;
        tx.commit()?;
        if let Some(token) = self.active.remove(id) {
            token.cancel()
        }
        Ok(true)
    }
}
