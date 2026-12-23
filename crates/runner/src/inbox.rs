//! Acknowledge server work only after the runner store commits.
mod relay;
use crate::Server;
use crate::{
    bake,
    ownership::{Error, client, post},
    queue, transcript,
};
use postgres::{Client, GenericClient, Transaction, error::SqlState};
use serde_json::{Value, json};

type Result<T> = std::result::Result<T, Error>;

const QUEUE_LOCK_NAMESPACE: i32 = 106_515;

const INBOX_PAGE: usize = 50;

fn normalize_timestamp(db: &mut impl GenericClient, ts: &str) -> Result<String> {
    if ts.is_empty() {
        return Err(Error::Unavailable);
    }
    let row = db
        .query_one(
            "SELECT to_char($1::text::timestamptz AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')",
            &[&ts],
        )
        .map_err(|e| {
            if matches!(
                e.code(),
                Some(&SqlState::INVALID_DATETIME_FORMAT | &SqlState::DATETIME_FIELD_OVERFLOW)
            ) {
                Error::Unavailable
            } else {
                Error::Storage(e)
            }
        })?;
    Ok(row.try_get(0)?)
}

fn lock_queue(tx: &mut Transaction<'_>) -> Result<()> {
    tx.query_one(
        "SELECT pg_advisory_xact_lock($1, hashtext(COALESCE(current_schema(), '')))",
        &[&QUEUE_LOCK_NAMESPACE],
    )?;
    Ok(())
}

fn queue_error(e: queue::Error) -> Error {
    match e {
        queue::Error::Database(e) => Error::Storage(e),
        queue::Error::Invalid => Error::Unavailable,
    }
}
fn verify_key_tx(tx: &mut Transaction<'_>, agent: &str, key: &str) -> Result<()> {
    if tx
        .query_opt(
            "SELECT FROM agent_runner_keys WHERE agent_id=$1 AND agent_key=$2 AND moved_away=0 FOR SHARE",
            &[&agent, &key],
        )?
        .is_none()
    {
        return Err(Error::Refused);
    }
    Ok(())
}

fn verify_key(db: &mut Client, agent: &str, key: &str) -> Result<()> {
    if db
        .query_opt(
            "SELECT FROM agent_runner_keys WHERE agent_id=$1 AND agent_key=$2 AND moved_away=0",
            &[&agent, &key],
        )?
        .is_none()
    {
        return Err(Error::Refused);
    }
    Ok(())
}

struct Door<'a> {
    addr: Server,
    http: ureq::Agent,
    key: &'a str,
}

impl Door<'_> {
    fn call(&self, action: &str, args: Value) -> Result<Value> {
        post(
            &self.http,
            &self.addr,
            self.key,
            &format!("actions/{action}"),
            args,
        )
    }

    fn task(&self, me: &Value, view: &Value) -> Result<Option<Value>> {
        let task = &view["task"];
        let thread = match task["threadId"].as_str().filter(|id| !id.is_empty()) {
            Some(id) => match self.call("open_thread", json!({"id": id})) {
                Ok(v) if v["thread"]["id"] == id && v["thread"]["deletedAt"].is_null() => Some(v),
                Err(Error::Missing) | Ok(_) => None,
                Err(e) => return Err(e),
            },
            None => None,
        };
        let mut docs = json!([]);
        let mut ended = json!([]);
        let team_id = task["teamId"].as_str().filter(|id| !id.is_empty());
        let in_team = team_id.is_some_and(|tid| {
            me["teams"]
                .as_array()
                .is_some_and(|ts| ts.iter().any(|t| t["id"].as_str() == Some(tid)))
        });
        if in_team {
            let mut people: Vec<&str> = me["ownerUserId"]
                .as_str()
                .filter(|s| !s.is_empty())
                .into_iter()
                .collect();
            if let Some(members) = thread.as_ref().and_then(|v| v["members"].as_array()) {
                for m in members {
                    if m["isAgent"] == false
                        && let Some(id) = m["id"].as_str().filter(|s| !s.is_empty())
                        && !people.contains(&id)
                    {
                        people.push(id);
                    }
                }
            }
            let about = if task["descriptionFormat"] == "html" {
                None
            } else {
                task["description"].as_str()
            }
            .or_else(|| task["title"].as_str())
            .unwrap_or("");
            let mut ctx = json!({"about": about, "teamId": team_id});
            if !people.is_empty() {
                ctx["people"] = json!(people);
            }
            docs = self.call("search_documents", json!({"forSession": ctx}))?;
            ended = match self.call(
                "search_sessions",
                json!({"taskId": task["id"], "state": "ended", "withHandoverNotes": true, "limit": 1}),
            ) {
                Ok(v) if v.is_array() => v,
                Err(Error::Refused) => return Err(Error::Refused),
                Err(Error::Unavailable | Error::Missing) | Ok(_) => return Ok(None),
                Err(e) => return Err(e),
            };
        }
        let identity = match self.call(
            "search_documents",
            json!({"parent": {"kind": "agent", "id": me["id"]}, "slot": "agent_file", "status": "active"}),
        ) {
            Ok(v) => Some(v),
            Err(Error::Missing) => None,
            Err(e) => return Err(e),
        };
        let persona = match identity.as_ref() {
            Some(v) => v
                .as_array()
                .ok_or(Error::Unavailable)?
                .first()
                .and_then(|d| d["body"].as_str()),
            None => None,
        };
        let mut request = bake::task(
            me,
            view,
            docs.as_array().ok_or(Error::Unavailable)?,
            ended[0]["handoverNotes"].as_str(),
        );
        request["agentConfig"] = bake::config(me, persona);
        if let Some(t) = thread {
            request["transcript"] = json!(transcript::thread_transcript(&t, None));
        }
        Ok(Some(request))
    }
}

fn stop_task(
    db: &mut Client,
    agent: &str,
    key: &str,
    task_id: &str,
    handoff: bool,
    now: &str,
) -> Result<()> {
    let mut tx = db.transaction()?;
    lock_queue(&mut tx)?;
    verify_key_tx(&mut tx, agent, key)?;

    tx.execute(
        "UPDATE agent_session_requests
         SET status = 'cancelled',
             claimed_by = NULL,
             claimed_at = NULL,
             claim_token = NULL,
             claim_expires_at = NULL,
             updated_at = $3
         WHERE agent_id = $1
           AND task_id = $2
           AND status IN ('pending', 'claimed')",
        &[&agent, &task_id, &now],
    )?;

    let reason = if handoff { "handoff" } else { "user_done" };
    tx.execute(
        "UPDATE agent_session_requests
         SET termination_reason = $4,
             termination_requested_at = $3,
             updated_at = $3
         WHERE agent_id = $1
           AND task_id = $2
           AND status = 'running'
           AND termination_reason IS NULL",
        &[&agent, &task_id, &now, &reason],
    )?;

    tx.commit()?;
    Ok(())
}

fn stop_session(
    db: &mut Client,
    agent: &str,
    key: &str,
    session_id: &str,
    now: &str,
) -> Result<()> {
    let mut tx = db.transaction()?;
    crate::sessions::lock_server_session(&mut tx, session_id).map_err(queue_error)?;
    lock_queue(&mut tx)?;
    verify_key_tx(&mut tx, agent, key)?;
    crate::sessions::stop_locked(&mut tx, agent, session_id, now).map_err(queue_error)?;
    tx.commit()?;
    Ok(())
}

enum StreamState {
    AlreadyHandled,
    Busy,
    Ready,
}

fn stream_state(
    db: &mut impl GenericClient,
    agent: &str,
    task_id: &str,
    stream: &str,
    key: &str,
    now: &str,
) -> Result<StreamState> {
    if db
        .query_opt(
            "SELECT 1 FROM agent_session_requests
             WHERE source_kind = 'task' AND source_id = $1 AND idempotency_key = $2
             LIMIT 1",
            &[&task_id, &key],
        )?
        .is_some()
    {
        return Ok(StreamState::AlreadyHandled);
    }
    let rows = db.query(
        "SELECT agent_id, status,
                (status = 'running' OR retry_after IS NULL OR retry_after::timestamptz <= $2::text::timestamptz) AS live
         FROM agent_session_requests
         WHERE stream_id = $1 AND status IN ('pending', 'claimed', 'running')",
        &[&stream, &now],
    )?;
    for row in &rows {
        let row_agent: &str = row.try_get(0)?;
        let status: &str = row.try_get(1)?;
        if row_agent == agent && matches!(status, "pending" | "claimed") {
            return Ok(StreamState::AlreadyHandled);
        }
    }
    for row in &rows {
        if row.try_get::<_, bool>(2)? {
            return Ok(StreamState::Busy);
        }
    }
    Ok(StreamState::Ready)
}

fn schedule(
    db: &mut Client,
    door: &Door,
    me: &Value,
    view: &Value,
    key: &str,
    now: &str,
) -> Result<bool> {
    let agent = me["id"].as_str().ok_or(Error::Unavailable)?;
    let task = &view["task"];
    let task_id = task["id"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or(Error::Unavailable)?;
    if !matches!(
        task["state"].as_str(),
        Some("ready" | "accepted" | "in_progress")
    ) {
        verify_key(db, agent, door.key)?;
        return Ok(true);
    }
    match task.get("ownerAgentId") {
        None | Some(Value::Null) => {}
        Some(Value::String(owner)) if owner.is_empty() || owner == agent => {}
        Some(Value::String(_)) => {
            verify_key(db, agent, door.key)?;
            return Ok(true);
        }
        _ => return Err(Error::Unavailable),
    }
    if !task["paused"].is_null() {
        return Ok(false);
    }
    let stream = format!("task:{task_id}");
    match stream_state(db, agent, task_id, &stream, key, now)? {
        StreamState::AlreadyHandled => {
            verify_key(db, agent, door.key)?;
            return Ok(true);
        }
        StreamState::Busy => return Ok(false),
        StreamState::Ready => {}
    }
    let Some(baked) = door.task(me, view)? else {
        return Ok(false);
    };
    let mut tx = db.transaction()?;
    lock_queue(&mut tx)?;
    verify_key_tx(&mut tx, agent, door.key)?;
    match stream_state(&mut tx, agent, task_id, &stream, key, now)? {
        StreamState::AlreadyHandled => {
            tx.commit()?;
            return Ok(true);
        }
        StreamState::Busy => {
            tx.commit()?;
            return Ok(false);
        }
        StreamState::Ready => {}
    }
    queue::enqueue(&mut tx, &baked, key, now).map_err(queue_error)?;
    tx.commit()?;
    Ok(true)
}

pub fn pickup(db: &mut Client, addr: impl Into<Server>, agent: &str, now: &str) -> Result<usize> {
    let addr = addr.into();
    if !addr.allowed() || agent.is_empty() || agent == "system:propagation" {
        return Err(Error::Refused);
    }
    let now = normalize_timestamp(db, now)?;
    let row = db
        .query_opt(
            "SELECT agent_key FROM agent_runner_keys WHERE agent_id=$1 AND moved_away=0",
            &[&agent],
        )?
        .ok_or(Error::Refused)?;
    let key: String = row.try_get(0)?;
    if key.trim().is_empty() || key.bytes().any(|b| b.is_ascii_control()) {
        return Err(Error::Refused);
    }
    let door = Door {
        addr,
        http: client(),
        key: &key,
    };
    let mut total_acted = 0;
    loop {
        let profile = door.call("open_user", json!({"unread": true}))?;
        let me = &profile["user"];
        if me["id"] != agent || me["kind"] != "ai" || me["role"] == "system" {
            return Err(Error::Refused);
        }
        let retired_run = me["run"] == true && me["status"] == "retired";
        let rows = profile["inbox"].as_array().ok_or(Error::Unavailable)?;
        let mut page_acted = 0;
        for row in rows {
            let row_id = row["id"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or(Error::Unavailable)?;
            let object_id = row["objectId"].as_str().filter(|s| !s.is_empty());
            match row["reason"].as_str() {
                Some("message" | "review_answered") => {
                    if !retired_run && !relay::handle(db, &door, me, row, &now)? {
                        continue;
                    }
                    verify_key(db, agent, &key)?;
                }
                Some("stop") => match object_id {
                    Some(id) => stop_session(db, agent, &key, id, &now)?,
                    None => verify_key(db, agent, &key)?,
                },
                Some("task_stop") => match object_id {
                    Some(id) => {
                        let handoff = match door.call("open_task", json!({"id": id})) {
                            Ok(view) => {
                                if view["task"]["id"] != id {
                                    return Err(Error::Unavailable);
                                }
                                let t = &view["task"];
                                t["ownerAgentId"].as_str() != Some(agent) || t["state"] == "done"
                            }
                            Err(Error::Missing) => false,
                            Err(e) => return Err(e),
                        };
                        stop_task(db, agent, &key, id, handoff, &now)?;
                    }
                    None => verify_key(db, agent, &key)?,
                },
                Some("task_run") => {
                    if retired_run {
                        verify_key(db, agent, &key)?;
                    } else if let Some(id) = object_id {
                        match door.call("open_task", json!({"id": id})) {
                            Ok(view) => {
                                if view["task"]["id"] != id {
                                    return Err(Error::Unavailable);
                                }
                                if !schedule(
                                    db,
                                    &door,
                                    me,
                                    &view,
                                    &format!("inbox:{row_id}"),
                                    &now,
                                )? {
                                    continue;
                                }
                            }
                            Err(Error::Missing) => verify_key(db, agent, &key)?,
                            Err(e) => return Err(e),
                        }
                    } else {
                        verify_key(db, agent, &key)?;
                    }
                }
                _ => continue,
            }
            door.call(
                "edit_user",
                json!({"id": agent, "inbox": {"read": [row_id]}}),
            )?;
            page_acted += 1;
            total_acted += 1;
        }
        if rows.len() < INBOX_PAGE || page_acted == 0 {
            break;
        }
    }
    Ok(total_acted)
}
