//! One blocking ownership loop per local runner database.
use crate::CancellationToken;
use crate::Server;
use hyperidle_domain::{dates::parse_rfc3339, log::timestamp};
use hyperidle_http::{Blocking, ClientRequest};
use hyperidle_pg::blocking::Client;
use hyperidle_storage::keys::*;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    time::{Duration, SystemTime},
};
#[derive(Debug)]
pub enum Error {
    Storage(hyperidle_pg::blocking::Error),
    Unavailable,
    Refused,
    Revoked,
    Invalid,
    Missing,
}
impl Error {
    /// Safe log summary without database DETAIL (which may carry stored values).
    pub(crate) fn summary(&self) -> String {
        match self {
            Self::Storage(e) => format_pg_error(e),
            Self::Unavailable => "Unavailable".into(),
            Self::Refused => "Refused".into(),
            Self::Revoked => "Revoked".into(),
            Self::Invalid => "Invalid".into(),
            Self::Missing => "Missing".into(),
        }
    }
}

pub(crate) fn format_pg_error(e: &hyperidle_pg::blocking::Error) -> String {
    match e.as_db_error() {
        Some(db) => format!("db error: {} {}", db.code().code(), db.message()),
        None => e.to_string(),
    }
}

impl From<hyperidle_pg::blocking::Error> for Error {
    fn from(e: hyperidle_pg::blocking::Error) -> Self {
        Self::Storage(e)
    }
}
type Result<T> = std::result::Result<T, Error>;
pub struct Owner {
    /// The runner's one blocking connection: it holds the profile lock and admits runs.
    pub(crate) db: Client,
    addr: Server,
    http: Blocking,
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
// The database runs on this computer (main.rs), so this is the clock it reads too.
pub(crate) fn now() -> String {
    later(Duration::ZERO)
}
pub(crate) fn later(by: Duration) -> String {
    timestamp(SystemTime::now() + by)
}
/// A moment handed in as text, as the database holds moments: UTC, to the millisecond.
pub(crate) fn canonical(at: &str) -> Option<String> {
    let (time, offset) = parse_rfc3339(at)?;
    // The domain parser accepts year zero and wider offsets than PostgreSQL.
    if at.starts_with("0000") || offset.abs() >= 16 * 3600 {
        return None;
    }
    // PostgreSQL rounds input to microseconds before to_char cuts off the milliseconds.
    Some(timestamp(time + Duration::from_nanos(500)))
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
    pub(crate) fn open(mut db: Client, addr: impl Into<Server>, person: &str) -> Result<Self> {
        let addr = addr.into();
        if !addr.allowed()
            || person.trim().is_empty()
            || person.bytes().any(|b| b.is_ascii_control())
        {
            return Err(Error::Refused);
        }
        let http = client();
        let active = load_held_agent_runner_keys(&mut db)?
            .into_iter()
            .map(|r| (r.agent_id, CancellationToken::new()))
            .collect();
        Ok(Self {
            db,
            addr,
            http,
            person: person.into(),
            active,
        })
    }
    pub fn new(db: Client, addr: impl Into<Server>, person: &str) -> Result<Self> {
        let mut owner = Self::open(db, addr, person)?;
        owner.check()?;
        Ok(owner)
    }
    pub fn cancellation(&self, id: &str) -> Option<CancellationToken> {
        self.active.get(id).map(CancellationToken::child_token)
    }
    /// Whether the agent's key is held, without a token that would hear of its loss.
    pub(crate) fn holds(&self, id: &str) -> bool {
        self.active.contains_key(id)
    }
    fn post(&self, path: &str, body: Value) -> Result<Value> {
        post(&self.http, &self.addr, &self.person, path, body).map_err(|e| match e {
            Error::Invalid => Error::Refused,
            other => other,
        })
    }
    /// Gives a retired run's key back. False while its last reports still need it.
    pub fn release(&mut self, id: &str, key: &str) -> Result<bool> {
        let released = release_agent_runner_key(&mut self.db, id, key)?;
        if released {
            self.active.remove(id);
        }
        Ok(released)
    }
    fn install(&mut self, id: &str, key: &str) -> Result<()> {
        if id.is_empty() || key.is_empty() {
            return Err(Error::Unavailable);
        }
        persist_agent_runner_key(&mut self.db, id, key, &now())?;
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
        // As the old app: before anybody has given a name there is nobody to run agents for.
        if me.get("user") == Some(&Value::Null) {
            return Ok(());
        }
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
        self.check_of(None)
    }
    /// Asks the server about the held keys of these agents, or of all.
    pub(crate) fn check_of(&mut self, only: Option<&HashSet<String>>) -> Result<()> {
        for row in load_held_agent_runner_keys(&mut self.db)? {
            if only.is_some_and(|ids| !ids.contains(&row.agent_id)) {
                continue;
            }
            if row.agent_id.is_empty()
                || row.agent_key.trim().is_empty()
                || row.agent_key.bytes().any(|b| b.is_ascii_control())
            {
                return Err(Error::Refused);
            }
            let request = ClientRequest::get(self.addr.api("health/auth"))
                .header("X-API-Key", &row.agent_key);
            let res = self.http.open(&request).map_err(|_| Error::Unavailable)?;
            match res.status() {
                401 => {
                    self.rejected(&row.agent_id, &row.agent_key)?;
                }
                200 => {
                    let body = res
                        .read_to_end_limited(4096)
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
        let at = now();
        let mut tx = self.db.transaction()?;
        if !mark_agent_runner_key_moved_away(&mut tx, id, key, &at)? {
            tx.rollback()?;
            return Ok(false);
        }
        tx.execute("UPDATE agent_session_requests SET status='cancelled',claim_token=NULL,claim_expires_at=NULL,claimed_by=NULL,claimed_at=NULL,updated_at=$2 WHERE agent_id=$1 AND status IN ('pending','claimed')",&[&id,&at])?;
        // The server closed this assignment. A later claim must never replay its reports.
        tx.execute(
            "UPDATE agent_session_requests SET termination_reason='ownership_lost',
            termination_requested_at=$2, updated_at=$2 WHERE agent_id=$1 AND status='running'",
            &[&id, &at],
        )?;
        tx.execute(
            "DELETE FROM pending_session_reports WHERE agent_id=$1",
            &[&id],
        )?;
        tx.commit()?;
        if let Some(token) = self.active.remove(id) {
            token.cancel()
        }
        Ok(true)
    }
}

pub(crate) fn client() -> Blocking {
    crate::server::http(Duration::from_secs(10))
}
pub(crate) fn post(
    http: &Blocking,
    addr: &Server,
    key: &str,
    path: &str,
    body: Value,
) -> Result<Value> {
    if !addr.allowed() {
        return Err(Error::Unavailable);
    }
    let request = ClientRequest::action(&addr.0, path, key, body);
    let res = http.open(&request).map_err(|_| Error::Unavailable)?;
    let status = res.status();
    match status {
        200 | 422 => {}
        401 => return Err(Error::Revoked),
        400 => return Err(Error::Invalid),
        403 => return Err(Error::Refused),
        _ => return Err(Error::Unavailable),
    }
    let body = res
        .read_to_end_limited(16 * 1024 * 1024)
        .map_err(|_| Error::Unavailable)?;
    decode(
        status,
        serde_json::from_slice(&body).map_err(|_| Error::Unavailable)?,
    )
}
fn decode(status: u16, mut reply: Value) -> Result<Value> {
    if status == 422 && reply["ok"] == false {
        return Err(if reply["problems"][0]["code"] == "not_found" {
            Error::Missing
        } else {
            Error::Refused
        });
    }
    if status != 200 || reply["ok"] != true || reply.get("data").is_none() {
        return Err(Error::Unavailable);
    }
    Ok(reply["data"].take())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn distinguish_missing_work_from_denied_requests() {
        let reply = json!({"ok":false,"problems":[{"code":"not_found","message":"Task gone"}]});
        assert!(matches!(decode(422, reply.clone()), Err(Error::Missing)));
        assert!(matches!(decode(200, reply), Err(Error::Unavailable)));
        assert!(matches!(
            decode(422, json!({"ok":false,"problems":[{"code":"forbidden"}]})),
            Err(Error::Refused)
        ));
        assert!(matches!(
            decode(200, json!({"ok":true})),
            Err(Error::Unavailable)
        ));
    }
    #[test]
    fn a_moment_is_kept_as_utc_to_the_millisecond() {
        for (given, kept) in [
            ("2026-01-01T00:00:00Z", Some("2026-01-01T00:00:00.000Z")),
            (
                "2026-01-01T00:30:00.4999+01:00",
                Some("2025-12-31T23:30:00.499Z"),
            ),
            ("0000-01-01T00:00:00Z", None),
            (
                "2026-01-01T00:00:00.9999999Z",
                Some("2026-01-01T00:00:01.000Z"),
            ),
            ("2026-01-01T00:00:00+16:00", None),
            ("not-a-time", None),
            ("", None),
        ] {
            assert_eq!(canonical(given).as_deref(), kept, "{given}");
        }
    }
}
